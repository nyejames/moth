//! Structural source routes, reverse demands and support coupling.

#[cfg(test)]
#[path = "tests/demand.rs"]
mod tests;

use super::super::metadata::{
    collect_terminator_loaded_locals, for_each_statement_read, for_each_terminator_read,
};
#[cfg(feature = "benchmark_counters")]
use super::super::{independent_fresh_literal, ordered_named_receiver};
use super::super::{may_order_stable_writes, ordered_forward_call, whole_forward_actual};
use super::independent_scalar_literal;
#[cfg(any(test, feature = "benchmark_counters"))]
use super::index::IndexCounts;
use super::index::{
    CallContinuation, CallRoute, DefinitionSite, EntryObservations, ForwardedOrdered, IndexedCall,
    IndexedSite, Input, LinearReplay, OrderedReplay, ReachingDefinition, ReachingWriters, Snapshot,
    SparseCfg, SparseFunction, SparseReplayPlan, SparseTransferIndex,
};
use super::is_heap;
use crate::compiler_frontend::analysis::borrow_checker::state::SmallSet;
use crate::compiler_frontend::analysis::borrow_checker::transfer::InlineVec;
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::collection::{
    CallStorage, call_member_result, call_member_writes,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::overlap::PlaceUse;
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::statement::{
    AssignmentRoute, AssignmentSource, assignment_source,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::call_semantics::{
    BorrowedCall, CallReturns,
};
use crate::compiler_frontend::analysis::borrow_checker::{BorrowCheckError, BorrowChecker};
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalReturnAlias};
use crate::compiler_frontend::hir::expression_store::{HirExpressionStore, HirProjection};
use crate::compiler_frontend::hir::expressions::{
    HirExpressionKind, HirMapOp, HirVariantCarrier, OPTION_SOME_FIELD_INDEX,
    OPTION_SOME_VARIANT_INDEX, ValueKind,
};
use crate::compiler_frontend::hir::hir_datatypes::classify_hir_type;
use crate::compiler_frontend::hir::hir_side_table::{
    CallOperandCallee, CallOperandDispatch, CallOperandSite, CallOperandStage, CallOperandStageKind,
};
use crate::compiler_frontend::hir::ids::{BlockId, FieldId, FunctionId, HirValueId, LocalId};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{
    CallOperandSiteId, HirStatementKind, HirWriteTarget,
};
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::public_call_summary::typed::{
    EntryPort, PermissionRequirement, PermissionTarget, PortId, ReachKind, SupportId,
    guard::{IdentityKind, Predicate, ProjectionCongruence},
    lane::{
        OrderedDescriptor, OrderedFreshRecipe, OrderedOperation, OrderedProvider, OrderedStream,
    },
};
use crate::compiler_frontend::public_call_summary::{CallField, PublicCallParameterAccess};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Bound::{Included, Unbounded};
use std::rc::Rc;
use std::sync::Arc;

pub(super) type TypedRoutes = BTreeMap<TypeId, Vec<Box<[CallField]>>>;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ResultSource {
    parameter: usize,
    input: Box<[CallField]>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ResultSources(BTreeMap<Box<[CallField]>, BTreeSet<ResultSource>>);

impl ResultSources {
    // A demand can select above a retained source or continue inside it.
    // Probe ancestors and then the contiguous range beneath the demand.
    fn select<'a>(
        &'a self,
        tail: &'a [CallField],
    ) -> impl Iterator<Item = (&'a ResultSource, &'a [CallField], &'a [CallField])> + 'a {
        let ancestors = (0..tail.len()).filter_map(move |length| {
            self.0
                .get(&tail[..length])
                .map(|sources| (sources, &[][..], &tail[length..]))
        });
        let descendants = self
            .0
            .range::<[CallField], _>((Included(tail), Unbounded))
            .take_while(move |(path, _)| path.starts_with(tail))
            .map(move |(path, sources)| (sources, &path[tail.len()..], &[][..]));
        ancestors
            .chain(descendants)
            .flat_map(|(sources, output, input)| {
                sources.iter().map(move |source| (source, output, input))
            })
    }

    fn from_declaration(inputs: &[Rc<TypedRoutes>], output: &TypedRoutes) -> Self {
        let mut sources = Self::default();
        for (parameter, input) in inputs.iter().enumerate() {
            for (ty, destinations) in output {
                let Some(paths) = input.get(ty) else { continue };
                for destination in destinations {
                    sources
                        .0
                        .entry(destination.clone())
                        .or_default()
                        .extend(paths.iter().map(|path| ResultSource {
                            parameter,
                            input: path.clone(),
                        }));
                }
            }
        }
        sources
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum StructuralOutput {
    Result((bool, usize)),
    Store(usize),
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum ResultDemand {
    Value(HirValueId, Box<[CallField]>),
    Place(IndexedPlace),
}

macro_rules! count_index_work {
    ($count:expr) => {{
        #[cfg(any(test, feature = "benchmark_counters"))]
        {
            $count;
        }
    }};
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum ValidationAccess {
    Read,
    ReadGraph,
    Replace,
    Mutate,
    MutateGraph,
    Acquire { operand: usize, deep: bool },
}

impl ValidationAccess {
    fn writes(self) -> bool {
        matches!(
            self,
            Self::Replace | Self::Mutate | Self::MutateGraph | Self::Acquire { .. }
        )
    }
}

impl From<PlaceUse> for ValidationAccess {
    fn from(usage: PlaceUse) -> Self {
        match usage {
            PlaceUse::Read => Self::ReadGraph,
            PlaceUse::ReadValue | PlaceUse::ReadDiscriminant | PlaceUse::ReadEntries => Self::Read,
            PlaceUse::Mutate { deep: true } | PlaceUse::Transfer => Self::MutateGraph,
            PlaceUse::Mutate { deep: false } | PlaceUse::WriteEntries | PlaceUse::Acquire => {
                Self::Mutate
            }
            PlaceUse::Replace => Self::Replace,
        }
    }
}

#[derive(Default)]
struct AccessSites {
    readers: InlineVec<usize>,
    writers: InlineVec<usize>,
}

type ValidationAccesses = BTreeMap<(TypeId, Option<CallField>), BTreeMap<EntryPort, AccessSites>>;

struct AcquisitionRoutes {
    node: usize,
    by_type: BTreeMap<TypeId, BTreeSet<(Option<CallField>, EntryPort)>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BindingAcquisition {
    writer: DefinitionSite,
    source: HirPlace,
}

impl std::hash::Hash for BindingAcquisition {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // One authored assignment site names exactly one source place.
        std::hash::Hash::hash(&self.writer, state);
    }
}

impl BindingAcquisition {
    fn source_use(self, at: IndexedSite) -> IndexedSite {
        if self.source.projections.is_empty() {
            at
        } else {
            self.writer.operation
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum BindingEvidence {
    Entry,
    OwnSlot(DefinitionSite),
    Alias {
        acquisition: BindingAcquisition,
        entry_slot: bool,
    },
}

#[derive(Clone, Copy)]
struct MutableOperand {
    value: HirValueId,
    site: IndexedSite,
    deep: bool,
    held: Option<CallOperandSiteId>,
}

#[derive(Default)]
struct MutableOperandEvent {
    acquisitions: InlineVec<usize>,
    dispatch: Option<CallOperandSiteId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum DemandKind {
    Value,
    Route,
    Guard(usize),
    Cell,
    Retarget,
    Reach(ReachKind),
    Validation(ValidationAccess),
}

impl DemandKind {
    fn writes(self) -> bool {
        matches!(
            self,
            Self::Cell | Self::Retarget | Self::Reach(ReachKind::EntryStructure)
        )
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct IndexedPlace {
    local: LocalId,
    path: Box<[CallField]>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ValueDemand {
    value: HirValueId,
    path: Box<[CallField]>,
    kind: DemandKind,
    before: IndexedSite,
}

impl Input {
    fn predecessor(self, path: &[CallField]) -> Option<ResultDemand> {
        match self {
            Self::Value(value) => Some(ResultDemand::Value(value, path.into())),
            Self::Jump(local) => Some(ResultDemand::Place(IndexedPlace {
                local,
                path: path.into(),
            })),
            Self::Member(receiver) => Some(ResultDemand::Value(
                receiver,
                join_selectors(&[CallField::Elem], path),
            )),
            Self::CallResult(..) | Self::IntrinsicResult => None,
        }
    }
}

enum ValuePredecessor {
    Load(IndexedPlace),
    Copy(HirPlace),
    Selected(HirValueId, Box<[CallField]>),
    Construction,
    None,
}

#[derive(Clone)]
enum StoreSource {
    Write(Input),
    Call(HirValueId, Box<[CallField]>),
}

#[derive(Clone, Copy)]
enum Observation {
    Place(HirPlace, DemandKind),
    Value(HirValueId),
}

pub(super) fn whole_write_can_retarget(
    place: HirPlace,
    source: Option<Input>,
    expressions: &HirExpressionStore,
) -> bool {
    place.projections.is_empty()
        && match source {
            Some(Input::Value(value)) => {
                let expression = expressions.expression(value);
                // Multi-bind, catch and private failure lanes commit through staged loads,
                // including rvalue loads of the edge local that Invoke defines.
                (expression.value_kind == ValueKind::Place
                    || matches!(expression.kind, HirExpressionKind::Load(_)))
                    && !HirWriteTarget::AssignPlace(place).is_direct_self_update_of(expression)
            }
            Some(Input::CallResult(..)) => true,
            Some(Input::Member(_) | Input::Jump(_) | Input::IntrinsicResult) | None => false,
        }
}

#[derive(Clone, Default)]
struct Supports(Vec<usize>);

impl Supports {
    fn insert(&mut self) -> usize {
        let id = self.0.len();
        self.0.push(id);
        id
    }

    fn root(&mut self, mut node: usize) -> usize {
        while self.0[node] != node {
            self.0[node] = self.0[self.0[node]];
            node = self.0[node];
        }
        node
    }

    fn couple(&mut self, left: usize, right: usize) {
        let left = self.root(left);
        let right = self.root(right);
        self.0[left.max(right)] = left.min(right);
    }

    fn couple_ports(
        &mut self,
        ports: &BTreeSet<PortId>,
        nodes: &[usize],
        #[cfg(any(test, feature = "benchmark_counters"))] counts: &mut IndexCounts,
    ) {
        let Some(&first) = ports.first() else {
            return;
        };
        for &other in ports.iter().skip(1) {
            #[cfg(any(test, feature = "benchmark_counters"))]
            {
                counts.compatibility_candidates += 1;
                counts.support_candidates += 1;
            }
            self.couple(nodes[first.0 as usize], nodes[other.0 as usize]);
        }
    }
}

struct LocalDemand {
    node: usize,
    id: usize,
    first: IndexedSite,
}

struct OrderedWrite {
    target: PortId,
    fresh: Option<Arc<OrderedFreshRecipe>>,
}

enum OrderedWrites {
    Scalar(Vec<PortId>),
    Qualified(Vec<OrderedOperation>),
}

impl OrderedWrites {
    fn push(&mut self, OrderedWrite { target, fresh }: OrderedWrite) {
        match self {
            Self::Scalar(ports) => {
                if let Some(recipe) = fresh {
                    let mut operations = Vec::with_capacity(ports.capacity().max(ports.len() + 1));
                    operations.extend(ports.iter().copied().map(OrderedOperation::Scalar));
                    operations.push(OrderedOperation::Fresh(target, recipe));
                    *self = Self::Qualified(operations);
                } else {
                    ports.push(target);
                }
            }
            Self::Qualified(operations) => operations.push(match fresh {
                Some(recipe) => OrderedOperation::Fresh(target, recipe),
                None => OrderedOperation::Scalar(target),
            }),
        }
    }

    fn freeze(self, support: SupportId) -> OrderedStream {
        let (scalar, qualified) = match &self {
            Self::Scalar(ports) => (&ports[..], &[][..]),
            Self::Qualified(operations) => (&[][..], &operations[..]),
        };
        let mut permissions: Vec<_> = scalar
            .iter()
            .copied()
            .chain(qualified.iter().map(|step| step.parts().0))
            .map(|port| PermissionRequirement {
                target: PermissionTarget::Cell(port),
                guard: Default::default(),
                prefix: None,
            })
            .collect();
        permissions.sort_unstable();
        permissions.dedup();
        let permissions = permissions.into_boxed_slice();
        match self {
            Self::Scalar(ports) => OrderedStream::Scalar {
                support,
                ports: ports.into_boxed_slice(),
                permissions,
            },
            Self::Qualified(operations) => OrderedStream::Qualified {
                support,
                operations: operations.into_boxed_slice(),
                permissions,
            },
        }
    }
}

pub(super) struct ForwardedCall<'a> {
    descriptor: &'a Arc<OrderedDescriptor>,
    formals: InlineVec<usize>,
}

impl ForwardedCall<'_> {
    fn cells(&self) -> impl Iterator<Item = (PortId, usize, &[CallField], CallField)> {
        self.descriptor.streams.iter().flat_map(|stream| {
            stream.permissions().iter().map(|permission| {
                let PermissionTarget::Cell(port) = permission.target else {
                    unreachable!("certified ordered permission is a cell");
                };
                let EntryPort::Edge(holder, field) = self.descriptor.ports[port.0 as usize] else {
                    unreachable!("certified ordered destination is an edge");
                };
                let EntryPort::Value { parameter, path } =
                    &self.descriptor.ports[holder.0 as usize]
                else {
                    unreachable!("certified ordered edge has a formal-relative holder");
                };
                (port, self.formals[*parameter], path.as_ref(), field)
            })
        })
    }
}

pub(super) struct DemandBuilder<'a, 'module> {
    checker: &'a BorrowChecker<'module>,
    call_contracts: Vec<BorrowedCall<'a>>,
    declaration_routes: &'a mut FxHashMap<TypeId, Rc<TypedRoutes>>,
    call_sources: FxHashMap<(usize, TypeId), Rc<ResultSources>>,
    call_inputs: FxHashMap<usize, InlineVec<Rc<TypedRoutes>>>,
    guard_candidates: Vec<(usize, TypeId, PortId)>,
    guard_groups: usize,
    projected_guard_pairs: Vec<(usize, usize)>,
    snapshot: &'a Snapshot<'module>,
    callees: &'a FxHashMap<FunctionId, SparseFunction>,
    field_ordinals: &'a FxHashMap<FieldId, CallField>,
    parameter_indices: &'a FxHashMap<LocalId, usize>,
    transfer: &'a SparseTransferIndex,
    #[cfg(any(test, feature = "benchmark_counters"))]
    counts: IndexCounts,
    supports: Supports,
    sites: BTreeMap<IndexedSite, Vec<usize>>,
    /// How many of a site's leading nodes `connect_site` already coupled with one another.
    joined_effects: FxHashMap<IndexedSite, usize>,
    call_components: Vec<(IndexedSite, SupportId, usize)>,
    reach_sites: BTreeMap<IndexedSite, usize>,
    pub(super) linear: bool,
    pub(super) has_call_guards: bool,
    stores: FxHashMap<LocalId, Vec<(IndexedPlace, IndexedSite, StoreSource)>>,
    result_nodes: BTreeMap<(bool, usize), usize>,
    local_nodes: FxHashMap<(IndexedPlace, DemandKind), LocalDemand>,
    local_demand_repeats: FxHashSet<(usize, IndexedSite)>,
    reaching_writers: ReachingWriters,
    ports: Vec<EntryPort>,
    port_index: FxHashMap<EntryPort, PortId>,
    port_nodes: Vec<usize>,
    derivation_only_wrappers: FxHashSet<usize>,
    validation_accesses: ValidationAccesses,
    acquisition_routes: FxHashMap<usize, AcquisitionRoutes>,
    // Match locations by the containing allocation's type and the selector,
    // not by the type of what was previously stored there.
    selector_index: BTreeMap<(TypeId, CallField), BTreeMap<PortId, Vec<usize>>>,
    written_selectors: BTreeMap<(TypeId, CallField), BTreeSet<PortId>>,
    holders_by_type: BTreeMap<TypeId, BTreeMap<PortId, Vec<usize>>>,
    wide_reach: BTreeMap<TypeId, BTreeSet<PortId>>,
    terminals_by_type: BTreeMap<TypeId, BTreeSet<PortId>>,
    edges_by_value_type: BTreeMap<TypeId, BTreeMap<PortId, Vec<usize>>>,
    wrappers_by_type: BTreeMap<TypeId, BTreeSet<PortId>>,
    constructed_fields: FxHashMap<HirValueId, FxHashMap<CallField, HirValueId>>,
    envelope: BTreeMap<(usize, Box<[CallField]>, DemandKind), usize>,
    work: VecDeque<(IndexedPlace, DemandKind, usize, IndexedSite)>,
    value_work: VecDeque<(ValueDemand, usize)>,
    value_nodes: FxHashMap<ValueDemand, usize>,
    path_ancestors: Vec<TypeId>,
}

impl<'a, 'module> DemandBuilder<'a, 'module> {
    pub(super) fn new(
        checker: &'a BorrowChecker<'module>,
        snapshot: &'a Snapshot<'module>,
        parameter_indices: &'a FxHashMap<LocalId, usize>,
        field_ordinals: &'a FxHashMap<FieldId, CallField>,
        callees: &'a FxHashMap<FunctionId, SparseFunction>,
        declaration_routes: &'a mut FxHashMap<TypeId, Rc<TypedRoutes>>,
        transfer: &'a SparseTransferIndex,
    ) -> Self {
        Self {
            checker,
            callees,
            call_contracts: Vec::with_capacity(snapshot.calls.len()),
            validation_accesses: BTreeMap::new(),
            acquisition_routes: FxHashMap::default(),
            declaration_routes,
            call_sources: FxHashMap::default(),
            call_inputs: FxHashMap::default(),
            guard_candidates: Vec::new(),
            guard_groups: 0,
            projected_guard_pairs: Vec::new(),
            snapshot,
            field_ordinals,
            transfer,
            parameter_indices,
            #[cfg(any(test, feature = "benchmark_counters"))]
            counts: IndexCounts {
                #[cfg(test)]
                index_builds: 1,
                ..IndexCounts::default()
            },
            supports: Supports::default(),
            sites: BTreeMap::new(),
            joined_effects: FxHashMap::default(),
            call_components: Vec::new(),
            reach_sites: BTreeMap::new(),
            linear: false,
            has_call_guards: false,
            stores: FxHashMap::default(),
            result_nodes: BTreeMap::new(),
            local_nodes: FxHashMap::default(),
            local_demand_repeats: FxHashSet::default(),
            reaching_writers: ReachingWriters::default(),
            ports: Vec::new(),
            port_index: FxHashMap::default(),
            port_nodes: Vec::new(),
            derivation_only_wrappers: FxHashSet::default(),
            terminals_by_type: BTreeMap::new(),
            edges_by_value_type: BTreeMap::new(),
            wrappers_by_type: BTreeMap::new(),
            constructed_fields: FxHashMap::default(),
            selector_index: BTreeMap::new(),
            written_selectors: BTreeMap::new(),
            holders_by_type: BTreeMap::new(),
            wide_reach: BTreeMap::new(),
            envelope: BTreeMap::new(),
            work: VecDeque::new(),
            value_work: VecDeque::new(),
            value_nodes: FxHashMap::default(),
            path_ancestors: Vec::new(),
        }
    }

    fn couple(&mut self, left: usize, right: usize) {
        count_index_work!(self.counts.support_candidates += 1);
        self.supports.couple(left, right);
    }

    fn port(&mut self, port: EntryPort, dependent: Option<usize>) -> PortId {
        if let EntryPort::Wrapper(parameter) = port {
            self.derivation_only_wrappers.remove(&parameter);
        }
        self.coordinate(port, dependent)
    }

    fn coordinate(&mut self, port: EntryPort, dependent: Option<usize>) -> PortId {
        let id = match self.port_index.entry(port) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => {
                let id = PortId(u32::try_from(self.ports.len()).expect("HIR demand port capacity"));
                self.ports.push(entry.key().clone());
                entry.insert(id);
                self.port_nodes.push(self.supports.insert());
                id
            }
        };
        if let Some(node) = dependent {
            self.couple(node, self.port_nodes[id.0 as usize]);
        }
        id
    }

    fn site(&mut self, site: IndexedSite) -> usize {
        let node = self.supports.insert();
        self.sites.entry(site).or_default().push(node);
        node
    }

    fn place_path(&self, place: HirPlace, tail: &[CallField]) -> IndexedPlace {
        let projections = self
            .checker
            .module
            .expressions
            .projections(place.projections);
        let path = projections
            .iter()
            .map(|projection| match projection {
                HirProjection::Field(field) => self.field_ordinals[field],
                HirProjection::Payload { variant, field, .. } => payload(*variant, *field),
                HirProjection::OptionInner => {
                    payload(OPTION_SOME_VARIANT_INDEX, OPTION_SOME_FIELD_INDEX)
                }
                HirProjection::Index(_) => CallField::Elem,
            })
            .chain(tail.iter().copied())
            .collect();
        IndexedPlace {
            local: place.root,
            path,
        }
    }

    fn unchanged_entry_pin(&self, source: HirPlace) -> bool {
        AssignmentRoute::for_source(source) == AssignmentRoute::Pin
            && self.parameter_indices.contains_key(&source.root)
            && !self.snapshot.definitions.contains_key(&source.root)
            && matches!(
                self.checker
                    .module
                    .expressions
                    .projections(source.projections),
                [HirProjection::Field(_)]
            )
    }

    fn demand_place(
        &mut self,
        mut place: IndexedPlace,
        mut kind: DemandKind,
        node: usize,
        before: IndexedSite,
    ) {
        count_index_work!(self.counts.access_incidences += 1);
        let prefix = self.finite_prefix(self.checker.local_types[&place.local], &place.path);
        if prefix != place.path.len() {
            // A recursive layout tail is a typed reach family, not a
            // new coordinate each time this path crosses a call or loop.
            place.path = place.path[..prefix].into();
            kind = if let DemandKind::Validation(access) = kind {
                DemandKind::Validation(match access {
                    ValidationAccess::Acquire { operand, .. } => ValidationAccess::Acquire {
                        operand,
                        deep: true,
                    },
                    access if access.writes() => ValidationAccess::MutateGraph,
                    _ => ValidationAccess::ReadGraph,
                })
            } else {
                DemandKind::Reach(if kind.writes() {
                    ReachKind::EntryStructure
                } else {
                    ReachKind::Referent
                })
            };
        }
        let id = self.local_nodes.len();
        match self.local_nodes.entry((place, kind)) {
            Entry::Occupied(entry) => {
                let first = entry.get();
                let owner = first.node;
                let (place, _) = entry.key();
                if first.first != before
                    && !((kind.writes() && place.path.is_empty()
                        || (self.snapshot.writes.is_empty() && self.snapshot.calls.is_empty()))
                        && !self.snapshot.definitions.contains_key(&place.local))
                    && self.local_demand_repeats.insert((first.id, before))
                {
                    self.work.push_back((place.clone(), kind, owner, before));
                }
                self.couple(owner, node);
            }
            Entry::Vacant(entry) => {
                self.work
                    .push_back((entry.key().0.clone(), kind, node, before));
                entry.insert(LocalDemand {
                    node,
                    id,
                    first: before,
                });
            }
        }
    }

    fn demand_value(
        &mut self,
        value: HirValueId,
        path: &[CallField],
        kind: DemandKind,
        node: usize,
        before: IndexedSite,
    ) {
        self.demand_value_path(value, path.into(), kind, node, before);
    }

    fn demand_value_path(
        &mut self,
        value: HirValueId,
        path: Box<[CallField]>,
        kind: DemandKind,
        node: usize,
        before: IndexedSite,
    ) {
        match self.value_nodes.entry(ValueDemand {
            value,
            path,
            kind,
            before,
        }) {
            Entry::Occupied(entry) => {
                let first = *entry.get();
                self.couple(first, node);
            }
            Entry::Vacant(entry) => {
                self.value_work.push_back((entry.key().clone(), node));
                entry.insert(node);
            }
        }
    }

    fn entry(&mut self, param: usize, place: &IndexedPlace, kind: DemandKind, node: usize) {
        if let DemandKind::Validation(access) = kind {
            self.record_validation_access(param, place, access, node);
            return;
        }
        let path = place.path.as_ref();
        let mut ty = self.checker.local_types[&place.local];
        let access =
            self.checker.public_call_summaries[&self.snapshot.function.id].parameters[param].access;
        let writable = access == PublicCallParameterAccess::Mutable;
        if kind.writes() && !writable {
            return;
        }
        let boundary_kind = if matches!(kind, DemandKind::Guard(_)) {
            DemandKind::Value
        } else {
            kind
        };
        self.envelope
            .insert((param, place.path.clone(), boundary_kind), node);
        if path.is_empty()
            && matches!(
                kind,
                DemandKind::Cell | DemandKind::Retarget | DemandKind::Reach(ReachKind::Cell)
            )
        {
            let terminal = self.port(EntryPort::Terminal(param), Some(node));
            self.terminals_by_type
                .entry(ty)
                .or_default()
                .insert(terminal);
            if kind != DemandKind::Cell {
                let wrapper = self.port(EntryPort::Wrapper(param), Some(node));
                self.wrappers_by_type.entry(ty).or_default().insert(wrapper);
                self.port(EntryPort::Immediate(param), Some(node));
            }
            // Even a write-only scalar needs an incoming provenance witness. Without
            // one, its implicit entry value and a dependency-free replacement look
            // identical at export, losing the write that kills the caller's old loan.
            if writable
                && classify_hir_type(ty, self.checker.type_environment)
                    .is_ok_and(|shape| !shape.has_in_place_mutation_surface())
            {
                self.port(
                    EntryPort::Value {
                        parameter: param,
                        path: Box::default(),
                    },
                    Some(node),
                );
            }
            return;
        }
        for (index, &selector) in path.iter().enumerate() {
            count_index_work!(self.counts.selector_incidences += 1);
            let final_cell =
                kind.writes() && index + 1 == path.len() && !matches!(kind, DemandKind::Reach(_));
            let holder = self.port(
                EntryPort::Value {
                    parameter: param,
                    path: path[..index].into(),
                },
                None,
            );
            // A guard reads current storage. Route-only candidates are
            // not observations, but a write through an aliased holder can
            // change the value that decides a guard on this path.
            let observed = kind != DemandKind::Route;
            if observed {
                self.holders_by_type
                    .entry(ty)
                    .or_default()
                    .entry(holder)
                    .or_default()
                    .push(node);
            }
            let edge = self.port(
                EntryPort::Edge(holder, selector),
                final_cell.then_some(node),
            );
            if observed {
                self.selector_index
                    .entry((ty, selector))
                    .or_default()
                    .entry(holder)
                    .or_default()
                    .push(node);
            }
            if final_cell {
                self.written_selectors
                    .entry((ty, selector))
                    .or_default()
                    .insert(holder);
            }
            ty = selector
                .type_child(ty, self.checker.type_environment)
                .expect("checked entry path");
            if observed && !selector.is_collapsed() {
                self.edges_by_value_type
                    .entry(ty)
                    .or_default()
                    .entry(edge)
                    .or_default()
                    .push(node);
            }
        }
        if matches!(
            kind,
            DemandKind::Value | DemandKind::Route | DemandKind::Guard(_) | DemandKind::Reach(_)
        ) || (kind == DemandKind::Cell
            && path.last().is_some_and(|field| !field.is_collapsed())
            && classify_hir_type(ty, self.checker.type_environment)
                .is_ok_and(|shape| !shape.has_in_place_mutation_surface()))
        {
            let port = self.port(
                EntryPort::Value {
                    parameter: param,
                    path: path.into(),
                },
                Some(node),
            );
            if let DemandKind::Guard(group) = kind
                && classify_hir_type(ty, self.checker.type_environment)
                    .is_ok_and(|shape| shape.has_in_place_mutation_surface())
            {
                self.guard_candidates.push((group, ty, port));
            }
            if matches!(kind, DemandKind::Reach(_))
                && classify_hir_type(ty, self.checker.type_environment)
                    .is_ok_and(|shape| shape.has_in_place_mutation_surface())
            {
                count_index_work!(self.counts.reach_incidences += 1);
                self.wide_reach.entry(ty).or_default().insert(port);
            }
        }
    }

    fn record_validation_access(
        &mut self,
        parameter: usize,
        place: &IndexedPlace,
        access: ValidationAccess,
        node: usize,
    ) {
        if let ValidationAccess::Acquire { operand, deep } = access {
            self.record_acquisition_routes(parameter, place, operand, deep);
            return;
        }
        let mut ty = self.checker.local_types[&place.local];
        let record = |this: &mut Self, ty, path: &[CallField], field, writes| {
            let location = EntryPort::Value {
                parameter,
                path: path.into(),
            };
            let sites = this
                .validation_accesses
                .entry((ty, field))
                .or_default()
                .entry(location)
                .or_default();
            if writes {
                sites.writers.push(node);
            } else {
                sites.readers.push(node);
            }
        };
        for (depth, &field) in place.path.iter().enumerate() {
            let path = &place.path[..depth];
            if field.is_collapsed() {
                // A collapsed path observes its family holder, not the
                // equality of any two arbitrary member occurrences.
                record(self, ty, path, None, access.writes());
                return;
            }
            let changes_cell = access == ValidationAccess::Replace && depth + 1 == place.path.len();
            record(self, ty, path, Some(field), changes_cell);
            if changes_cell {
                // A live read of the aggregate also observes its changed field.
                record(self, ty, path, None, true);
                return;
            }
            ty = field
                .type_child(ty, self.checker.type_environment)
                .expect("validated access path");
        }
        if access != ValidationAccess::Replace
            && classify_hir_type(ty, self.checker.type_environment)
                .is_ok_and(|shape| shape.has_in_place_mutation_surface())
        {
            record(self, ty, &place.path, None, access.writes());
        }
        if matches!(
            access,
            ValidationAccess::ReadGraph | ValidationAccess::MutateGraph
        ) {
            // A live aggregate operand observes its readable graph. A user
            // call through a mutable operand can touch its writable graph.
            // Named descendants are coordinates; collapsed members are not.
            for (child, paths) in self.typed_routes(ty).iter() {
                if !classify_hir_type(*child, self.checker.type_environment)
                    .is_ok_and(|shape| shape.has_in_place_mutation_surface())
                {
                    continue;
                }
                for path in paths {
                    if !path.is_empty() && !path.iter().any(|field| field.is_collapsed()) {
                        let path = join_selectors(&place.path, path);
                        record(self, *child, &path, None, access.writes());
                    }
                }
            }
        }
    }

    fn record_acquisition_routes(
        &mut self,
        parameter: usize,
        place: &IndexedPlace,
        operand: usize,
        deep: bool,
    ) {
        let mut ty = self.checker.local_types[&place.local];
        let record = |this: &mut Self, ty, field, path: &[CallField]| {
            this.acquisition_routes
                .get_mut(&operand)
                .expect("competing acquisition has a demand node")
                .by_type
                .entry(ty)
                .or_default()
                .insert((
                    field,
                    EntryPort::Value {
                        parameter,
                        path: path.into(),
                    },
                ));
        };
        for (depth, &field) in place.path.iter().enumerate() {
            if field.is_collapsed() {
                record(self, ty, None, &place.path[..depth]);
                return;
            }
            if depth + 1 == place.path.len() {
                record(self, ty, Some(field), &place.path[..depth]);
            }
            ty = field
                .type_child(ty, self.checker.type_environment)
                .expect("validated acquisition path");
        }
        let writable = |ty| {
            classify_hir_type(ty, self.checker.type_environment)
                .is_ok_and(|shape| shape.has_in_place_mutation_surface())
        };
        if writable(ty) {
            record(self, ty, None, &place.path);
        }
        if deep {
            for (child, paths) in self.typed_routes(ty).iter() {
                if writable(*child) {
                    for path in paths.iter().filter(|path| {
                        !path.is_empty() && !path.iter().any(|field| field.is_collapsed())
                    }) {
                        let path = join_selectors(&place.path, path);
                        record(self, *child, None, &path);
                    }
                }
            }
        }
    }

    fn visit_place(
        &mut self,
        place: IndexedPlace,
        kind: DemandKind,
        node: usize,
        before: IndexedSite,
    ) {
        let writes =
            kind.writes() || matches!(kind, DemandKind::Validation(access) if access.writes());
        let parameter = self.parameter_indices.get(&place.local).copied();
        let replaces_binding =
            writes && place.path.is_empty() && matches!(kind, DemandKind::Validation(_));
        let reaching = if replaces_binding {
            // Whole-place validation writes inspect the binding acquisition,
            // not the payload writer they replace.
            InlineVec::Empty
        } else {
            self.place_writers(
                place.local,
                before,
                self.snapshot.definitions.get(&place.local),
                parameter.is_some(),
            )
        };
        if let Some(param) = parameter
            && (writes || reaching.contains(&ReachingDefinition::Entry))
        {
            self.entry(param, &place, kind, node);
        }
        self.demand_stored_sources(&place, kind, node, before);
        if !matches!(kind, DemandKind::Validation(_)) {
            for writer in reaching.iter() {
                // Keep independent intrinsic definitions as backward-flow
                // kills, not sparse materialisation roots. Their result has
                // no predecessor carrier; observable updates and control
                // effects are selected separately.
                if let ReachingDefinition::Input(site, source) = writer
                    && *source != Input::IntrinsicResult
                {
                    count_index_work!(self.counts.reverse_visits += 1);
                    self.sites.entry(site.operation).or_default().push(node);
                }
            }
        }
        if let Some(route) = self.snapshot.alias_locals.get(&place.local)
            && (writes || (matches!(route, AssignmentRoute::Pin) && !self.stores.is_empty()))
            && let Some(definitions) = self.snapshot.definitions.get(&place.local)
        {
            for binding in self.reaching_bindings(place.local, before, definitions) {
                let BindingEvidence::Alias { acquisition, .. } = binding else {
                    continue;
                };
                if writes {
                    let next = self.place_path(acquisition.source, &place.path);
                    let kind = if !next.path.is_empty() && kind == DemandKind::Retarget {
                        DemandKind::Cell
                    } else {
                        kind
                    };
                    self.demand_place(next, kind, node, acquisition.source_use(before));
                } else if self.unchanged_entry_pin(acquisition.source) {
                    // The physical cell is fixed at acquisition, but a load
                    // can see stores reaching that same cell at this use.
                    let cell = self.place_path(acquisition.source, &place.path);
                    self.demand_stored_sources(&cell, kind, node, before);
                }
            }
        }
        if writes && place.path.is_empty() && !matches!(kind, DemandKind::Reach(_)) {
            return;
        }
        for writer in reaching {
            let ReachingDefinition::Input(site, source) = writer else {
                continue;
            };
            count_index_work!(self.counts.reverse_visits += 1);
            if let Some(predecessor) = source.predecessor(&place.path) {
                self.demand_predecessor(predecessor, kind, node, site.operation);
                if let Input::Member(receiver) = source {
                    let referent = match kind {
                        DemandKind::Validation(_) => kind,
                        _ => DemandKind::Reach(ReachKind::Referent),
                    };
                    self.demand_value(receiver, &[], referent, node, site.operation);
                }
            } else if let Input::CallResult(call, slot) = source {
                self.demand_call_result(call, slot, &place, kind, node);
            }
        }
    }

    fn place_writers(
        &mut self,
        local: LocalId,
        before: IndexedSite,
        definitions: Option<&InlineVec<(DefinitionSite, Input)>>,
        needs_entry: bool,
    ) -> InlineVec<ReachingDefinition> {
        match definitions {
            None => {
                if needs_entry {
                    InlineVec::One(ReachingDefinition::Entry)
                } else {
                    InlineVec::Empty
                }
            }
            // Intrinsics still kill other writers. With no other row or
            // incoming parameter, however, there is no carrier to demand.
            Some(InlineVec::One((_, Input::IntrinsicResult))) if !needs_entry => InlineVec::Empty,
            Some(definitions) => self.reaching(local, before, definitions),
        }
    }

    fn reaching(
        &mut self,
        local: LocalId,
        before: IndexedSite,
        definitions: &[(DefinitionSite, Input)],
    ) -> InlineVec<ReachingDefinition> {
        self.snapshot.reaching_definitions(
            self.transfer,
            local,
            definitions,
            before,
            &mut self.reaching_writers,
            #[cfg(any(test, feature = "benchmark_counters"))]
            &mut self.counts,
        )
    }

    /// Find the first acquisition in the reaching binding's lifetime. An
    /// update to an existing link writes through it, even when its RHS would
    /// have acquired a link from a slot.
    fn reaching_bindings(
        &mut self,
        local: LocalId,
        before: IndexedSite,
        definitions: &[(DefinitionSite, Input)],
    ) -> InlineVec<BindingEvidence> {
        let parameter = self.parameter_indices.contains_key(&local);
        let target = HirPlace::local(local);
        let mut pending = InlineVec::One((before, None::<BindingAcquisition>));
        let mut expanded = FxHashSet::default();
        let mut accepted = FxHashSet::default();
        let mut evidence = InlineVec::Empty;
        while let Some((before, later_acquisition)) = pending.pop() {
            count_index_work!(self.counts.binding_attempts += 1);
            if !expanded.insert((before, later_acquisition)) {
                continue;
            }
            let mut emit = |binding| {
                if accepted.insert(binding) {
                    evidence.push(binding);
                }
            };
            for writer in self.reaching(local, before, definitions) {
                match writer {
                    ReachingDefinition::Entry => {
                        if parameter {
                            // Entry may already be linked; only the slot arm
                            // can take the first authored acquisition.
                            emit(BindingEvidence::Entry);
                            if let Some(acquisition) = later_acquisition {
                                emit(BindingEvidence::Alias {
                                    acquisition,
                                    entry_slot: true,
                                });
                            }
                        }
                    }
                    ReachingDefinition::Input(site, input) => {
                        let acquisition = if let Input::Value(value) = input
                            && let AssignmentSource::Place(source) = assignment_source(
                                &self.checker.module.expressions,
                                &target,
                                value,
                                site.defines_binding,
                            ) {
                            Some(BindingAcquisition {
                                writer: site,
                                source,
                            })
                        } else {
                            None
                        };
                        let acquisition = acquisition.or(later_acquisition);
                        if site.defines_binding {
                            emit(acquisition.map_or(
                                BindingEvidence::OwnSlot(site),
                                |acquisition| BindingEvidence::Alias {
                                    acquisition,
                                    entry_slot: false,
                                },
                            ));
                        } else {
                            if let Some(new) = acquisition
                                && Some(new) != later_acquisition
                                && (self.snapshot.alias_locals.contains_key(&new.source.root)
                                    || parameter
                                    || !new.source.projections.is_empty())
                            {
                                // An indirect self-route or partial pin can
                                // preserve the slot. Until shape is proved, keep
                                // the later candidate in the indexing marginal.
                                pending.push((site.operation, later_acquisition));
                            }
                            pending.push((site.operation, acquisition));
                        }
                    }
                    ReachingDefinition::Cleared(_) => {}
                }
            }
        }
        count_index_work!(self.counts.binding_evidence += evidence.len());
        evidence
    }

    fn demand_predecessor(
        &mut self,
        predecessor: ResultDemand,
        kind: DemandKind,
        node: usize,
        before: IndexedSite,
    ) {
        match predecessor {
            ResultDemand::Value(value, path) => {
                self.demand_value_path(value, path, kind, node, before)
            }
            ResultDemand::Place(place) => self.demand_place(place, kind, node, before),
        }
    }

    fn value_predecessor(&self, value: HirValueId, tail: &[CallField]) -> ValuePredecessor {
        match self.checker.module.expressions.expression(value).kind {
            HirExpressionKind::Load(place) => ValuePredecessor::Load(self.place_path(place, tail)),
            HirExpressionKind::Copy(place) => ValuePredecessor::Copy(place),
            HirExpressionKind::Cast {
                source,
                policy: BuiltinCastPolicyId::FoldedCollectionCapacityErasure,
            } => ValuePredecessor::Selected(source, tail.into()),
            HirExpressionKind::OptionPayloadGet { source } => ValuePredecessor::Selected(
                source,
                join_selectors(
                    &[payload(OPTION_SOME_VARIANT_INDEX, OPTION_SOME_FIELD_INDEX)],
                    tail,
                ),
            ),
            // Every capture feeds the loans its callback carries.
            HirExpressionKind::Closure { .. } => ValuePredecessor::Construction,
            ref kind if kind.is_aggregate_construction() => ValuePredecessor::Construction,
            _ => ValuePredecessor::None,
        }
    }

    fn typed_routes(&mut self, ty: TypeId) -> Rc<TypedRoutes> {
        Rc::clone(self.declaration_routes.entry(ty).or_insert_with(|| {
            let env = self.checker.type_environment;
            let mut routes = TypedRoutes::new();
            let mut pending = vec![(ty, Vec::new(), Vec::new(), false)];
            while let Some((ty, path, mut ancestors, in_family)) = pending.pop() {
                routes
                    .entry(ty)
                    .or_default()
                    .push(path.clone().into_boxed_slice());
                if ancestors.contains(&ty) {
                    continue;
                }
                ancestors.push(ty);
                let _: Result<(), std::convert::Infallible> =
                    CallField::for_each_child(ty, env, |field, child| {
                        let mut child_path = path.clone();
                        child_path.push(field);
                        let enter_family = !in_family && field.is_collapsed();
                        let ancestors = if enter_family {
                            Vec::new()
                        } else {
                            ancestors.clone()
                        };
                        pending.push((child, child_path, ancestors, in_family || enter_family));
                        Ok(())
                    });
            }
            Rc::new(routes)
        }))
    }

    fn declaration_sources(&mut self, call: usize, output: TypeId) -> Rc<ResultSources> {
        if let Some(sources) = self.call_sources.get(&(call, output)) {
            return Rc::clone(sources);
        }
        let output_routes = self.typed_routes(output);
        let sources = Rc::new(ResultSources::from_declaration(
            &self.call_inputs[&call],
            &output_routes,
        ));
        self.call_sources
            .insert((call, output), Rc::clone(&sources));
        sources
    }

    fn visit_result_routes(
        &mut self,
        position: usize,
        slot: Option<usize>,
        result: &IndexedPlace,
        mut visit: impl FnMut(&mut Self, HirValueId, &ResultSource, &[CallField], &[CallField]),
    ) {
        let call = &self.snapshot.calls[position];
        let declaration;
        let sources = match call.target {
            CallTarget::Local(target) => {
                let Some(sources) = self.callees.get(target).and_then(|callee| {
                    callee
                        .boundary_sources
                        .get(&StructuralOutput::Result(outcome_slot(slot)))
                }) else {
                    return;
                };
                sources
            }
            CallTarget::External(_) => return,
            _ => {
                declaration =
                    self.declaration_sources(position, self.checker.local_types[&result.local]);
                &declaration
            }
        };
        count_index_work!(self.counts.reverse_visits += result.path.len() + 1);
        for (source, output, tail) in sources.select(&result.path) {
            count_index_work!(self.counts.reverse_visits += 1);
            visit(self, call.args[source.parameter], source, output, tail);
        }
    }

    /// Couple a node with every effect of one site.
    fn connect_site(&mut self, node: usize, site: IndexedSite) {
        let Some(effects @ [first, ..]) = self.sites.get(&site).map(Vec::as_slice) else {
            return;
        };
        // An earlier call already joined these, so one of them stands for them all.
        let joined = self.joined_effects.entry(site).or_default();
        for &effect in std::iter::once(first).chain(&effects[(*joined).max(1)..]) {
            count_index_work!(self.counts.support_candidates += 1);
            self.supports.couple(node, effect);
        }
        *joined = effects.len();
    }

    fn demand_call_result(
        &mut self,
        call_index: usize,
        slot: Option<usize>,
        place: &IndexedPlace,
        kind: DemandKind,
        node: usize,
    ) {
        let call = &self.snapshot.calls[call_index];
        let projected = self.projected_local_call(call_index);
        let validation = matches!(kind, DemandKind::Validation(_));
        if let Some(&reach) = self.reach_sites.get(&call.site) {
            self.couple(node, reach);
        }
        if let Some(callee) = projected {
            if let Some(&selected) = callee.result_supports.get(&outcome_slot(slot)) {
                for &(site, support, other) in &self.call_components {
                    if site == call.site && support == selected {
                        self.supports.couple(node, other);
                    }
                }
                if !validation {
                    self.call_components.push((call.site, selected, node));
                }
            }
        } else {
            self.connect_site(node, call.site);
            if !validation
                && let CallTarget::Local(target) = call.target
                && let Some(&callee_support) = self
                    .callees
                    .get(target)
                    .and_then(|callee| callee.result_supports.get(&outcome_slot(slot)))
            {
                let site = self.site(call.site);
                self.couple(node, site);
                self.call_components.push((call.site, callee_support, node));
            }
        }
        if slot == Some(0)
            && let Some(receiver) = call_member_result(call.target)
        {
            self.demand_member(call.args[receiver], &place.path, kind, node, call.site);
            return;
        }
        let reach = match kind {
            DemandKind::Reach(reach) => reach,
            kind if kind.writes() => ReachKind::EntryStructure,
            _ => ReachKind::Referent,
        };
        let preserves_source = |output: &[CallField], tail: &[CallField]| {
            (reach != ReachKind::Cell || output.is_empty())
                && (!kind.writes() || matches!(kind, DemandKind::Reach(_)) || !tail.is_empty())
        };
        match self.call_contracts[call_index].returns() {
            CallReturns::External(slots) => {
                if let Some(slot) = slot.and_then(|index| slots.get(index))
                    && let ExternalReturnAlias::AliasArgs(indices) = &slot.alias
                {
                    for &index in indices {
                        self.demand_opaque_result(
                            call.args[index],
                            place,
                            kind,
                            reach,
                            node,
                            call.site,
                        );
                    }
                }
            }
            CallReturns::Summary(_) => {
                if matches!(call.target, CallTarget::Local(_)) {
                    if projected.is_none() && reach != ReachKind::Cell {
                        for &actual in call.args {
                            let demand = if validation {
                                kind
                            } else {
                                DemandKind::Reach(reach)
                            };
                            self.demand_value(actual, &[], demand, node, call.site);
                        }
                    }
                } else {
                    for &actual in call.args {
                        self.demand_opaque_result(actual, place, kind, reach, node, call.site);
                    }
                }
                self.visit_result_routes(
                    call_index,
                    slot,
                    place,
                    |builder, actual, source, output, tail| {
                        if preserves_source(output, tail) {
                            builder.demand_value_path(
                                actual,
                                join_selectors(&source.input, tail),
                                kind,
                                node,
                                call.site,
                            );
                        }
                    },
                );
            }
            CallReturns::Fresh => {}
        }
    }

    fn demand_opaque_result(
        &mut self,
        actual: HirValueId,
        result: &IndexedPlace,
        kind: DemandKind,
        reach: ReachKind,
        node: usize,
        before: IndexedSite,
    ) {
        let root = if matches!(kind, DemandKind::Validation(_)) {
            kind
        } else {
            DemandKind::Reach(reach)
        };
        self.demand_value(actual, &[], root, node, before);
        // An opaque whole-argument alias provides no construction route.
        // Its selectors can only be refined when the result has the same type.
        if !result.path.is_empty()
            && self.checker.module.expressions.expression(actual).ty
                == self.checker.local_types[&result.local]
        {
            self.demand_value(actual, &result.path, kind, node, before);
        }
    }

    fn demand_member(
        &mut self,
        receiver: HirValueId,
        tail: &[CallField],
        kind: DemandKind,
        node: usize,
        before: IndexedSite,
    ) {
        let path = join_selectors(&[CallField::Elem], tail);
        self.demand_value_path(receiver, path, kind, node, before);
        let holder = if matches!(kind, DemandKind::Validation(_)) {
            kind
        } else {
            DemandKind::Reach(ReachKind::Referent)
        };
        self.demand_value(receiver, &[], holder, node, before);
    }

    fn constructed_field(&mut self, value: HirValueId, selector: CallField) -> Option<HirValueId> {
        let fields = self.constructed_fields.entry(value).or_insert_with(|| {
            let expressions = &self.checker.module.expressions;
            let HirExpressionKind::StructConstruct { fields, .. } =
                expressions.expression(value).kind
            else {
                unreachable!("only struct constructions have indexed fields");
            };
            let fields = expressions.struct_fields(fields);
            count_index_work!(self.counts.reach_incidences += fields.len());
            fields
                .iter()
                .map(|&(field, value)| (self.field_ordinals[&field], value))
                .collect()
        });
        fields.get(&selector).copied()
    }

    fn visit_value(
        &mut self,
        value: HirValueId,
        tail: &[CallField],
        kind: DemandKind,
        node: usize,
        before: IndexedSite,
    ) {
        let expressions = &self.checker.module.expressions;
        match self.value_predecessor(value, tail) {
            ValuePredecessor::Load(place) => self.demand_place(place, kind, node, before),
            ValuePredecessor::Copy(place) => {
                let source = self.place_path(place, tail);
                let kind = if matches!(kind, DemandKind::Validation(_)) {
                    kind
                } else {
                    // One copy is one new graph, so its parts must share a support. Separate
                    // supports would each name the value that both parts reach.
                    if !tail.is_empty() {
                        self.demand_value(value, &[], DemandKind::Value, node, before);
                    }
                    DemandKind::Value
                };
                self.demand_place(source, kind, node, before);
            }
            ValuePredecessor::Selected(value, path) => {
                self.demand_value_path(value, path, kind, node, before);
            }
            ValuePredecessor::Construction => {
                if kind.writes() && !matches!(kind, DemandKind::Reach(_)) && tail.len() == 1 {
                    // Replacing a fresh aggregate's own cell cannot write
                    // through the object previously stored in that cell.
                    return;
                }
                self.join_uses(value, tail, kind, node, before);
                if let Some((&selector, tail)) = tail.split_first()
                    && self.visit_constructed_children(
                        value,
                        Some(selector),
                        |builder, _, child| {
                            builder.demand_value(child, tail, kind, node, before);
                        },
                    )
                {
                    return;
                }
                for child in expressions.child_values(value) {
                    let kind = if matches!(kind, DemandKind::Validation(_)) {
                        kind
                    } else {
                        DemandKind::Value
                    };
                    self.demand_value(child, &[], kind, node, before);
                }
            }
            ValuePredecessor::None => {
                self.join_uses(value, tail, kind, node, before);
                if let DemandKind::Validation(_) = kind {
                    for child in expressions.child_values(value) {
                        self.demand_value(
                            child,
                            &[],
                            DemandKind::Validation(ValidationAccess::ReadGraph),
                            node,
                            before,
                        );
                    }
                }
            }
        }
    }

    /// Give every use of a new value one support. Text and empty literals have no children where
    /// their uses could meet, and separate supports would each name their own value.
    fn join_uses(
        &mut self,
        value: HirValueId,
        tail: &[CallField],
        kind: DemandKind,
        node: usize,
        before: IndexedSite,
    ) {
        let ty = self.checker.module.expressions.expression(value).ty;
        if tail.is_empty()
            && !matches!(kind, DemandKind::Value | DemandKind::Validation(_))
            && is_heap(self.checker, ty).is_ok_and(|heap| heap)
        {
            self.demand_value(value, &[], DemandKind::Value, node, before);
        }
    }

    /// Visit the selected construction edge, or expose child selectors for output routing.
    /// A selector of the right kind may name an absent variant or field.
    fn visit_constructed_children(
        &mut self,
        value: HirValueId,
        selector: Option<CallField>,
        mut visit: impl FnMut(&mut Self, CallField, HirValueId),
    ) -> bool {
        let expressions = &self.checker.module.expressions;
        match (&expressions.expression(value).kind, selector) {
            (HirExpressionKind::StructConstruct { fields, .. }, selected) => {
                if let Some(selector @ CallField::Field(_)) = selected {
                    if let Some(child) = self.constructed_field(value, selector) {
                        visit(self, selector, child);
                    }
                } else if selected.is_none() {
                    let fields = expressions.struct_fields(*fields);
                    count_index_work!(self.counts.selector_incidences += fields.len());
                    for &(id, child) in fields {
                        visit(self, self.field_ordinals[&id], child);
                    }
                } else {
                    return false;
                }
            }
            (
                HirExpressionKind::VariantConstruct {
                    carrier,
                    fields,
                    variant_index,
                },
                selected,
            ) => {
                let fields = expressions.variant_fields(*fields);
                let common = match carrier {
                    HirVariantCarrier::Choice { choice_id } => {
                        &self.checker.module.choices[choice_id.0 as usize].common_fields[..]
                    }
                    HirVariantCarrier::Option => &[],
                };
                match selected {
                    Some(selector @ CallField::Field(ordinal)) => {
                        if let Some(child) = common
                            .get(ordinal as usize)
                            .and_then(|_| fields.get(ordinal as usize))
                        {
                            visit(self, selector, child.value);
                        }
                    }
                    Some(selector @ CallField::Payload { variant, field }) => {
                        if variant as usize == *variant_index
                            && let Some(child) = fields.get(common.len() + field as usize)
                        {
                            visit(self, selector, child.value);
                        }
                    }
                    None => {
                        for (index, child) in fields.iter().enumerate() {
                            let selector = if index < common.len() {
                                CallField::Field(index as u32)
                            } else {
                                payload(*variant_index, index - common.len())
                            };
                            visit(self, selector, child.value);
                        }
                    }
                    _ => return false,
                }
            }
            (HirExpressionKind::Collection(values), None | Some(CallField::Elem)) => {
                for &child in expressions.values(*values) {
                    visit(self, CallField::Elem, child);
                }
            }
            (
                HirExpressionKind::MapLiteral(entries),
                None | Some(CallField::Elem | CallField::MapKey),
            ) => {
                for entry in expressions.map_entries(*entries) {
                    if selector != Some(CallField::Elem) {
                        visit(self, CallField::MapKey, entry.key);
                    }
                    if selector != Some(CallField::MapKey) {
                        visit(self, CallField::Elem, entry.value);
                    }
                }
            }
            _ => return false,
        }
        true
    }

    fn drain_demands(&mut self) {
        loop {
            while let Some((place, kind, node, before)) = self.work.pop_front() {
                count_index_work!(self.counts.reverse_visits += 1);
                self.visit_place(place, kind, node, before);
            }
            let Some((
                ValueDemand {
                    value,
                    path,
                    kind,
                    before,
                },
                node,
            )) = self.value_work.pop_front()
            else {
                break;
            };
            count_index_work!(self.counts.reverse_visits += 1);
            self.visit_value(value, &path, kind, node, before);
        }
    }

    pub(super) fn collect_roots(&mut self) {
        let expressions = &self.checker.module.expressions;
        for &(site, place, source) in &self.snapshot.writes {
            #[cfg(feature = "benchmark_counters")]
            if !place.projections.is_empty()
                && self.parameter_indices.contains_key(&place.root)
                && matches!(source, Some(Input::Value(value))
                    if independent_scalar_literal(expressions, value)
                        || (independent_fresh_literal(expressions, value)
                            && ordered_named_receiver(expressions.projections(place.projections))
                                .is_some()))
            {
                add_frontend_counter(FrontendCounter::BorrowOrderedCandidateOperations, 1);
            }
            let node = self.site(site);
            let retargets = whole_write_can_retarget(place, source, expressions);
            let kind = if retargets {
                DemandKind::Retarget
            } else {
                DemandKind::Cell
            };
            self.observe(Observation::Place(place, kind), node, site);
            let cell_reach = DemandKind::Reach(ReachKind::Cell);
            match source {
                Some(Input::Value(value)) => {
                    self.observe(Observation::Value(value), node, site);
                    if retargets {
                        self.demand_value(value, &[], cell_reach, node, site);
                    }
                    if let AssignmentSource::Place(source) =
                        assignment_source(expressions, &place, value, false)
                        && !source.projections.is_empty()
                        && let Some(&formal) = self.parameter_indices.get(&source.root)
                        && self.parameter_indices.contains_key(&place.root)
                    {
                        // A pin borrows the holder's origin without deciding
                        // the holder's own wrapper role.
                        let wrapper = EntryPort::Wrapper(formal);
                        if !self.port_index.contains_key(&wrapper) {
                            self.derivation_only_wrappers.insert(formal);
                        }
                        self.coordinate(wrapper, Some(node));
                        // A projection is an edge coordinate when edited,
                        // but a pin reads the holder's allocation itself.
                        let projected = self.place_path(source, &[]);
                        let (_, holder) = projected.path.split_last().expect("projected source");
                        self.port(
                            EntryPort::Value {
                                parameter: formal,
                                path: holder.into(),
                            },
                            Some(node),
                        );
                    }
                }
                Some(Input::CallResult(call, slot)) => self.demand_call_result(
                    call,
                    slot,
                    &self.place_path(place, &[]),
                    cell_reach,
                    node,
                ),
                Some(Input::Member(_) | Input::Jump(_) | Input::IntrinsicResult) | None => {}
            }
        }

        for &(site, op, receiver, args) in &self.snapshot.maps {
            if op.requires_mutable_receiver() || op == HirMapOp::Get {
                let node = self.site(site);
                let kind = if op.requires_mutable_receiver() {
                    ReachKind::EntryStructure
                } else {
                    ReachKind::Referent
                };
                self.demand_value(receiver, &[], DemandKind::Reach(kind), node, site);
                if op.requires_mutable_receiver() {
                    self.demand_value(receiver, &[CallField::Elem], DemandKind::Cell, node, site);
                    self.demand_value(receiver, &[CallField::MapKey], DemandKind::Cell, node, site);
                }
                if op == HirMapOp::Set {
                    for &argument in args {
                        self.observe(Observation::Value(argument), node, site);
                    }
                }
            }
        }

        for &(site, error, values) in &self.snapshot.returns {
            for (slot, &value) in values.iter().enumerate() {
                let node = self.site(site);
                if let Some(&previous) = self.result_nodes.get(&(error, slot)) {
                    self.couple(previous, node);
                } else {
                    self.result_nodes.insert((error, slot), node);
                }
                self.observe(Observation::Value(value), node, site);
            }
        }
    }

    fn collect_validation_roots(&mut self, transfer: &SparseTransferIndex) {
        if self.snapshot.function.params.is_empty() {
            return;
        }
        let expressions = &self.checker.module.expressions;
        let mutable_alias = |local, value| {
            transfer.mutable[transfer.local_indices[&local]]
                && expressions.expression(value).value_kind == ValueKind::Place
        };
        let may_mutate = !self.snapshot.writes.is_empty()
            || self
                .snapshot
                .maps
                .iter()
                .any(|&(_, op, _, _)| op.requires_mutable_receiver())
            || self
                .snapshot
                .calls
                .iter()
                .zip(&self.call_contracts)
                .any(|(call, contract)| {
                    (0..call.args.len()).any(|index| contract.is_mutable(index))
                })
            || self.snapshot.definitions.iter().any(|(&local, sources)| {
                sources.iter().any(|&(_, input)| match input {
                    Input::Value(value) => mutable_alias(local, value),
                    _ => false,
                })
            });
        if !may_mutate {
            return;
        }

        let read = DemandKind::Validation(ValidationAccess::ReadGraph);
        let mutate = DemandKind::Validation(ValidationAccess::Mutate);
        for &(site, place, _) in &self.snapshot.writes {
            let node = self.supports.insert();
            self.connect_site(node, site);
            self.demand_place(
                self.place_path(place, &[]),
                DemandKind::Validation(ValidationAccess::Replace),
                node,
                site,
            );
        }
        for (position, call) in self.snapshot.calls.iter().enumerate() {
            let node = self.supports.insert();
            let storage = CallStorage::for_target(call.target);
            for (parameter, &arg) in call.args.iter().enumerate() {
                let usage = storage.argument_usage(
                    parameter,
                    self.call_contracts[position].is_mutable(parameter),
                );
                let kind = DemandKind::Validation(usage.into());
                self.demand_value(arg, &[], kind, node, call.site);
            }
            if let CallTarget::Local(target) = call.target
                && let Some(callee) = self.callees.get(target)
            {
                // A local call's authored writes can change a sibling route
                // that this body observes, even when it returns no value.
                for ((parameter, path, kind), &support) in &callee.envelope {
                    let access = match kind {
                        DemandKind::Cell | DemandKind::Retarget => {
                            DemandKind::Validation(ValidationAccess::Replace)
                        }
                        DemandKind::Reach(ReachKind::EntryStructure) => mutate,
                        _ => continue,
                    };
                    let observer = self.supports.insert();
                    for &(site, owner, other) in &self.call_components {
                        if site == call.site && support == owner {
                            self.supports.couple(observer, other);
                        }
                    }
                    self.demand_value(call.args[*parameter], path, access, observer, call.site);
                }
            }
        }
        for &(site, op, receiver, args) in &self.snapshot.maps {
            let node = self.supports.insert();
            let usage =
                CallStorage::for_map_op(op).argument_usage(0, op.requires_mutable_receiver());
            self.demand_value(
                receiver,
                &[],
                DemandKind::Validation(usage.into()),
                node,
                site,
            );
            for &arg in args {
                self.demand_value(arg, &[], read, node, site);
            }
        }
        for block in &self.snapshot.blocks {
            let block = &self.checker.module.blocks[self.checker.block_index_by_id[block]];
            for (position, statement) in block.statements.iter().enumerate() {
                let site = (block.id.0, position);
                match statement.kind {
                    HirStatementKind::Write {
                        target: HirWriteTarget::DefineLocal(local),
                        value,
                    } if mutable_alias(local, value) => {
                        let node = self.supports.insert();
                        self.demand_value(value, &[], mutate, node, site);
                    }
                    HirStatementKind::ReserveCallOperand { operand, .. } => {
                        // The operand itself is indexed with its dispatch
                        // access mode; this is not a second shared read.
                        if let HirExpressionKind::Load(place) | HirExpressionKind::Copy(place) =
                            expressions.expression(operand).kind
                        {
                            let mut indexes = expressions.place_index_values(place).peekable();
                            if indexes.peek().is_some() {
                                let node = self.supports.insert();
                                for index in indexes {
                                    self.demand_value(index, &[], read, node, site);
                                }
                            }
                        }
                    }
                    HirStatementKind::Call { .. } | HirStatementKind::MapOp { .. } => {}
                    _ => for_each_statement_read(expressions, statement, |value| {
                        let node = self.supports.insert();
                        self.demand_value(value, &[], read, node, site);
                    }),
                }
            }
            if !matches!(
                block.terminator,
                HirTerminator::Invoke {
                    operation: HirFallibleOperation::Call { .. }
                        | HirFallibleOperation::MapOp { .. },
                    ..
                } | HirTerminator::NeverCall { .. }
            ) {
                for_each_terminator_read(expressions, &block.terminator, |value| {
                    let node = self.supports.insert();
                    self.demand_value(value, &[], read, node, (block.id.0, block.statements.len()));
                });
            }
        }
    }

    fn validation_acquisitions(
        &mut self,
        transfer: &SparseTransferIndex,
    ) -> BTreeSet<(usize, usize)> {
        let mut operands = Vec::new();
        let mut events = BTreeMap::<IndexedSite, MutableOperandEvent>::new();
        let mut record = |site, value, usage, held| {
            events
                .entry(site)
                .or_default()
                .acquisitions
                .push(operands.len());
            operands.push(MutableOperand {
                value,
                site,
                deep: matches!(usage, PlaceUse::Mutate { deep: true }),
                held,
            });
        };
        let schedule = self
            .checker
            .call_operand_schedule(self.snapshot.function.id);
        let blocks = &self.checker.module.blocks;
        let expressions = &self.checker.module.expressions;
        let mut has_staged_mutable = false;
        if let Some(schedule) = schedule {
            for &block_id in &self.snapshot.blocks {
                let Some(positions) = transfer.scheduled_positions.get(&block_id) else {
                    continue;
                };
                let block = &blocks[self.checker.block_index_by_id[&block_id]];
                for &position in &**positions {
                    let Some(statement) = block.statements.get(position) else {
                        continue;
                    };
                    let Some(stage) = schedule.at_stage(statement.id) else {
                        continue;
                    };
                    if !matches!(
                        stage.kind,
                        CallOperandStageKind::Whole
                            | CallOperandStageKind::ProjectedPin
                            | CallOperandStageKind::FreshMutableValue
                    ) {
                        continue;
                    }
                    if stage.kind == CallOperandStageKind::FreshMutableValue
                        && let HirStatementKind::Write { value, .. } = statement.kind
                        && matches!(
                            expressions.expression(value).kind,
                            HirExpressionKind::Copy(_)
                        )
                    {
                        // This compiler-only operand owns the new graph. A
                        // named copy reached by the reverse walk, by contrast,
                        // can preserve shared children within that graph.
                        continue;
                    }
                    let site = schedule
                        .site(stage.key.site)
                        .expect("validated operand stage");
                    let storage = match &site.callee {
                        CallOperandCallee::Callable(target) => CallStorage::for_target(target),
                        CallOperandCallee::Map(op) => CallStorage::for_map_op(*op),
                    };
                    record(
                        (block_id.0, position),
                        stage.presentation,
                        storage.argument_usage(stage.key.abi_slot as usize, true),
                        Some(stage.key.site),
                    );
                    has_staged_mutable = true;
                }
            }
        }
        for (call, contract) in self.snapshot.calls.iter().zip(&self.call_contracts) {
            let mutable = (0..call.args.len()).filter(|&index| contract.is_mutable(index));
            if !has_staged_mutable && mutable.clone().nth(1).is_none() {
                continue;
            }
            let staged = self.call_operand_schedule(call);
            let storage = CallStorage::for_target(call.target);
            for index in mutable {
                if matches!(
                    expressions.expression(call.args[index]).kind,
                    HirExpressionKind::Copy(_)
                ) {
                    continue;
                }
                if staged.is_none_or(|site| {
                    site.stages()
                        .all(|stage| stage.key.abi_slot as usize != index)
                }) {
                    record(
                        call.site,
                        call.args[index],
                        storage.argument_usage(index, true),
                        None,
                    );
                }
            }
        }
        if has_staged_mutable {
            for &(site, op, receiver, _) in &self.snapshot.maps {
                if op.requires_mutable_receiver()
                    && self
                        .operand_site(site)
                        .is_none_or(|site| site.stages().all(|stage| stage.key.abi_slot != 0))
                {
                    record(
                        site,
                        receiver,
                        CallStorage::for_map_op(op).argument_usage(0, true),
                        None,
                    );
                }
            }
        }

        let mut pairs = BTreeSet::new();
        for event in events.values() {
            // Unstaged operands keep their acquisitions through dispatch. Their
            // authored order is used by transfer to diagnose the later operand.
            for (index, &operand) in event.acquisitions.iter().enumerate() {
                for &prior in &event.acquisitions[..index] {
                    pairs.insert((prior, operand));
                }
            }
        }

        if let Some(schedule) = schedule.filter(|_| has_staged_mutable && operands.len() > 1) {
            for (&block, positions) in &transfer.scheduled_positions {
                let body = &blocks[self.checker.block_index_by_id[&block]];
                for &position in &**positions {
                    let dispatch = body
                        .statements
                        .get(position)
                        .map_or(CallOperandDispatch::Terminator(block), |statement| {
                            CallOperandDispatch::Statement(statement.id)
                        });
                    if let Some(site) = schedule.at_dispatch(dispatch) {
                        events.entry((block.0, position)).or_default().dispatch = Some(site);
                    }
                }
            }
            let entry = self.snapshot.function.entry;
            let mut incoming = FxHashMap::default();
            incoming.insert(entry, SmallSet::<(CallOperandSiteId, usize)>::Empty);
            let mut pending = VecDeque::from([entry]);
            let mut queued = FxHashSet::from_iter([entry]);
            while let Some(block) = pending.pop_front() {
                queued.remove(&block);
                let mut held = incoming[&block].clone();
                for (_, event) in events.range((block.0, 0)..=(block.0, usize::MAX)) {
                    for &operand in event.acquisitions.iter() {
                        // Never pair incoming alternatives with one another. A
                        // later acquisition competes with each only while held.
                        for &(_, prior) in held.as_slice() {
                            if prior != operand {
                                pairs.insert((prior.min(operand), prior.max(operand)));
                            }
                        }
                        if let Some(site) = operands[operand].held {
                            held.insert((site, operand));
                        }
                    }
                    if let Some(site) = event.dispatch {
                        held = held
                            .as_slice()
                            .iter()
                            .copied()
                            .filter(|entry| entry.0 != site)
                            .collect();
                    }
                }
                for (edge, &target) in transfer.successors[&block].iter().enumerate() {
                    let exits = schedule.successor_exits(block, edge);
                    let surviving = held
                        .as_slice()
                        .iter()
                        .copied()
                        .filter(|entry| !exits.contains(&entry.0));
                    let changed = match incoming.entry(target) {
                        Entry::Vacant(entry) => {
                            entry.insert(surviving.collect());
                            true
                        }
                        Entry::Occupied(mut entry) => {
                            let incoming = entry.get_mut();
                            let size = incoming.as_slice().len();
                            for occupant in surviving {
                                incoming.insert(occupant);
                            }
                            incoming.as_slice().len() != size
                        }
                    };
                    if changed && queued.insert(target) {
                        pending.push_back(target);
                    }
                }
            }
        }

        // Reverse demands are needed only for operands with an actual rival,
        // not for unrelated sequential writes or single-operand calls.
        let competing: BTreeSet<_> = pairs.iter().flat_map(|&(a, b)| [a, b]).collect();
        for operand in competing {
            let MutableOperand {
                value, site, deep, ..
            } = operands[operand];
            let node = self.supports.insert();
            self.acquisition_routes.insert(
                operand,
                AcquisitionRoutes {
                    node,
                    by_type: BTreeMap::new(),
                },
            );
            self.demand_value(
                value,
                &[],
                DemandKind::Validation(ValidationAccess::Acquire { operand, deep }),
                node,
                site,
            );
        }
        pairs
    }

    fn index_store(
        &mut self,
        place: IndexedPlace,
        site: IndexedSite,
        sources: impl Iterator<Item = StoreSource>,
    ) {
        let destinations = self.store_destinations(place, site);
        if let InlineVec::One(place) = destinations {
            self.record_store_sources(place, site, sources);
        } else {
            // Preserve source order when multiple projected destinations share a local.
            for source in sources {
                for place in &*destinations {
                    self.stores.entry(place.local).or_default().push((
                        place.clone(),
                        site,
                        source.clone(),
                    ));
                }
            }
        }
    }

    fn store_destinations(
        &mut self,
        place: IndexedPlace,
        before: IndexedSite,
    ) -> InlineVec<IndexedPlace> {
        let Some(definitions) = self.store_definitions(&place) else {
            return InlineVec::One(place);
        };
        if self.finite_prefix(self.checker.local_types[&place.local], &place.path)
            != place.path.len()
        {
            return InlineVec::Empty;
        }
        let mut pending = InlineVec::Empty;
        self.push_store_predecessors(&place, before, definitions, &mut pending);
        if pending.is_empty() {
            return InlineVec::One(place);
        }
        let mut seen = FxHashSet::from_iter([(place.clone(), before)]);
        let mut emitted = FxHashSet::from_iter([place.clone()]);
        let mut destinations = InlineVec::One(place);
        while let Some((place, before)) = pending.pop() {
            let prefix = self.finite_prefix(self.checker.local_types[&place.local], &place.path);
            if prefix != place.path.len() || !seen.insert((place.clone(), before)) {
                continue;
            }
            if let Some(definitions) = self.store_definitions(&place) {
                self.push_store_predecessors(&place, before, definitions, &mut pending);
            }
            if emitted.insert(place.clone()) {
                destinations.push(place);
            }
        }
        destinations
    }

    fn store_definitions(
        &self,
        place: &IndexedPlace,
    ) -> Option<&'a InlineVec<(DefinitionSite, Input)>> {
        if place.path.is_empty() && !self.snapshot.alias_locals.contains_key(&place.local) {
            return None;
        }
        self.snapshot.definitions.get(&place.local)
    }

    fn push_store_predecessors(
        &mut self,
        place: &IndexedPlace,
        before: IndexedSite,
        definitions: &InlineVec<(DefinitionSite, Input)>,
        pending: &mut InlineVec<(IndexedPlace, IndexedSite)>,
    ) {
        if place.path.is_empty() {
            for binding in self.reaching_bindings(place.local, before, definitions) {
                if let BindingEvidence::Alias { acquisition, .. } = binding {
                    let at = acquisition.source_use(before);
                    pending.push((self.place_path(acquisition.source, &[]), at));
                }
            }
            return;
        }
        for writer in self.place_writers(place.local, before, Some(definitions), false) {
            let ReachingDefinition::Input(site, definition) = writer else {
                continue;
            };
            let at = site.operation;
            match definition.predecessor(&place.path) {
                Some(ResultDemand::Value(value, path)) => {
                    self.visit_store_places(value, path, |place| pending.push((place, at)));
                }
                Some(ResultDemand::Place(place)) => pending.push((place, at)),
                None if matches!(definition, Input::IntrinsicResult) => {}
                None => {
                    let Input::CallResult(position, slot) = definition else {
                        unreachable!("only call results need result routing");
                    };
                    self.visit_result_routes(
                        position,
                        slot,
                        place,
                        |builder, actual, source, output, tail| {
                            // A result slot is not its source wrapper. A
                            // store beneath a forwarded allocation is.
                            if output.is_empty() && !tail.is_empty() {
                                builder.visit_store_places(
                                    actual,
                                    join_selectors(&source.input, tail),
                                    |place| pending.push((place, at)),
                                );
                            }
                        },
                    );
                }
            }
        }
    }

    fn record_store_sources(
        &mut self,
        place: IndexedPlace,
        site: IndexedSite,
        mut sources: impl Iterator<Item = StoreSource>,
    ) {
        let Some(mut source) = sources.next() else {
            return;
        };
        let rows = self.stores.entry(place.local).or_default();
        for next in sources {
            rows.push((place.clone(), site, source));
            source = next;
        }
        rows.push((place, site, source));
    }

    fn visit_store_places(
        &mut self,
        value: HirValueId,
        path: Box<[CallField]>,
        mut visit: impl FnMut(IndexedPlace),
    ) {
        let mut pending = InlineVec::One((value, path));
        while let Some((value, path)) = pending.pop() {
            match self.value_predecessor(value, &path) {
                ValuePredecessor::Load(place) => visit(place),
                ValuePredecessor::Selected(value, path) => pending.push((value, path)),
                ValuePredecessor::Construction => {
                    // The selected cell belongs to this new aggregate; only a
                    // write beneath its contents can alias the source object.
                    if let Some((&selector, tail)) = path.split_first()
                        && !tail.is_empty()
                    {
                        self.visit_constructed_children(value, Some(selector), |_, _, child| {
                            pending.push((child, tail.into()));
                        });
                    }
                }
                ValuePredecessor::Copy(_) | ValuePredecessor::None => {}
            }
        }
    }

    pub(super) fn collect_stores(&mut self) {
        let expressions = &self.checker.module.expressions;
        for &(site, place, source) in &self.snapshot.writes {
            if let Some(source) = source
                && (!place.projections.is_empty()
                    || self.parameter_indices.contains_key(&place.root)
                    || self.snapshot.alias_locals.contains_key(&place.root))
            {
                self.index_store(
                    self.place_path(place, &[]),
                    site,
                    std::iter::once(StoreSource::Write(source)),
                );
            }
        }
        for (position, call) in self.snapshot.calls.iter().enumerate() {
            for (parameter, &actual) in call.args.iter().enumerate() {
                if !self.call_contracts[position].is_mutable(parameter) {
                    continue;
                }
                let declaration;
                let routes = match call.target {
                    CallTarget::Local(id) => {
                        let Some(routes) = self.callees.get(id).and_then(|callee| {
                            callee
                                .boundary_sources
                                .get(&StructuralOutput::Store(parameter))
                        }) else {
                            continue;
                        };
                        routes
                    }
                    CallTarget::External(_) => continue,
                    _ => {
                        declaration =
                            self.declaration_sources(position, expressions.expression(actual).ty);
                        &declaration
                    }
                };
                for (output, sources) in &routes.0 {
                    let mut destinations = InlineVec::Empty;
                    // A write to the actual's own cell and one below its
                    // referent cross different construction edges.
                    self.visit_store_places(actual, output.clone(), |place| {
                        destinations.push(place)
                    });
                    for destination in destinations {
                        self.index_store(
                            destination,
                            call.site,
                            sources.iter().map(|source| {
                                StoreSource::Call(call.args[source.parameter], source.input.clone())
                            }),
                        );
                    }
                }
            }
        }
    }

    /// Both the support walk and boundary routing use the same possible
    /// store predecessors. A route never justifies an executed write.
    fn visit_stored_sources(
        &mut self,
        place: &IndexedPlace,
        mut visit: impl FnMut(&mut Self, IndexedSite, ResultDemand, &[CallField]),
    ) {
        let Some(stores) = self.stores.remove(&place.local) else {
            return;
        };
        for (target, site, source) in &stores {
            let (output, input) = if let Some(tail) = place.path.strip_prefix(target.path.as_ref())
            {
                (&[][..], tail)
            } else if let Some(tail) = target.path.strip_prefix(place.path.as_ref()) {
                (tail, &[][..])
            } else {
                continue;
            };
            let predecessor = match source {
                // A call update is also a definition of the result local.
                StoreSource::Write(input_source) => input_source.predecessor(input),
                StoreSource::Call(actual, source) => {
                    Some(ResultDemand::Value(*actual, join_selectors(source, input)))
                }
            };
            if let Some(predecessor) = predecessor {
                visit(self, *site, predecessor, output);
            }
        }
        self.stores.insert(place.local, stores);
    }

    fn demand_stored_sources(
        &mut self,
        place: &IndexedPlace,
        kind: DemandKind,
        node: usize,
        before: IndexedSite,
    ) {
        if kind.writes() && place.path.is_empty() {
            return;
        }
        self.visit_stored_sources(place, |builder, site, input, _| {
            if !builder.store_may_precede(site, before) {
                return;
            }
            if matches!(kind, DemandKind::Validation(_)) {
                builder.connect_site(node, site);
            } else {
                builder.sites.entry(site).or_default().push(node);
            }
            builder.demand_predecessor(input, kind, node, site);
        });
    }

    fn guard_group(&mut self) -> usize {
        let group = self.guard_groups;
        self.guard_groups += 1;
        group
    }

    pub(super) fn collect_call_contracts(&mut self) -> Result<(), BorrowCheckError> {
        let checker = self.checker;
        let signatures = checker.call_signatures();
        for call in &self.snapshot.calls {
            self.call_contracts.push(signatures.resolve(
                call.target,
                call.args.len(),
                &checker.diagnostics,
            )?);
        }
        Ok(())
    }

    pub(super) fn collect_call_roots(
        &mut self,
        dependencies_acyclic: bool,
    ) -> Result<Option<ForwardedCall<'a>>, BorrowCheckError> {
        self.collect_call_contracts()?;
        if let Some(forwarded) = self.ordered_forwarding(dependencies_acyclic) {
            self.collect_forwarded_roots(&forwarded)?;
            return Ok(Some(forwarded));
        }
        let checker = self.checker;
        let expressions = &checker.module.expressions;
        for (position, call) in self.snapshot.calls.iter().enumerate() {
            if let CallTarget::Local(target) = call.target {
                if let Some(callee) = self.callees.get(target) {
                    self.project_local_call_roots(call, callee, FxHashMap::default())?;
                }
                continue;
            }
            if !matches!(call.target, CallTarget::External(_)) {
                // A read-only call's execution and reach are observable even
                // when no support consumes its result. Don't select an
                // unused result tuple merely to follow the continuation.
                let contract = self.call_contracts[position];
                let node = if (0..call.args.len()).any(|index| contract.is_mutable(index)) {
                    self.site(call.site)
                } else {
                    let node = self.supports.insert();
                    self.reach_sites.insert(call.site, node);
                    node
                };
                let mut identity_types = FxHashMap::<TypeId, usize>::default();
                let inputs: InlineVec<_> = call
                    .args
                    .iter()
                    .map(|&actual| {
                        let routes = self.typed_routes(expressions.expression(actual).ty);
                        for (ty, paths) in routes.iter() {
                            *identity_types.entry(*ty).or_default() += paths
                                .iter()
                                .filter(|path| {
                                    path.last().is_none_or(|field| !field.is_collapsed())
                                })
                                .count();
                        }
                        routes
                    })
                    .collect();
                let guard = DemandKind::Guard(self.guard_group());
                for (index, (&actual, routes)) in call.args.iter().zip(&*inputs).enumerate() {
                    let writable = contract.is_mutable(index);
                    if writable {
                        self.demand_value(actual, &[], DemandKind::Retarget, node, call.site);
                    }
                    for (ty, paths) in routes.iter() {
                        let allocation = is_heap(checker, *ty)?;
                        for path in paths {
                            // The collapsed family itself is not a singleton, but a
                            // named child still has a separately observable identity.
                            let named = path.last().is_none_or(|field| !field.is_collapsed());
                            let kind = if allocation && named && identity_types[ty] > 1 {
                                self.has_call_guards = true;
                                guard
                            } else {
                                DemandKind::Route
                            };
                            self.demand_value(actual, path, kind, node, call.site);
                            if writable && !path.is_empty() {
                                self.demand_value(actual, path, DemandKind::Cell, node, call.site);
                            }
                        }
                    }
                }
                self.call_inputs.insert(position, inputs);
                continue;
            }

            let contract = self.call_contracts[position];
            let is_mutable = |index| contract.is_mutable(index);
            if (0..call.args.len()).any(is_mutable) {
                let node = self.site(call.site);
                let member_writes = call_member_writes(call.target);
                if let Some(&receiver) = call.args.first() {
                    for &field in member_writes {
                        self.demand_value(receiver, &[field], DemandKind::Cell, node, call.site);
                    }
                }
                for (index, &actual) in call.args.iter().enumerate() {
                    if is_mutable(index) {
                        if member_writes.is_empty() {
                            self.demand_value(actual, &[], DemandKind::Retarget, node, call.site);
                        }
                        if is_heap(self.checker, expressions.expression(actual).ty)? {
                            self.demand_value(
                                actual,
                                &[],
                                DemandKind::Reach(ReachKind::EntryStructure),
                                node,
                                call.site,
                            );
                        }
                    }
                    self.demand_value(actual, &[], DemandKind::Value, node, call.site);
                }
            }
        }
        Ok(None)
    }

    fn project_local_call_roots(
        &mut self,
        call: &IndexedCall<'_>,
        callee: &SparseFunction,
        mut nodes: FxHashMap<SupportId, usize>,
    ) -> Result<(), BorrowCheckError> {
        // Preserve each independently certified callee component unless the
        // caller has already chosen an owner for its ordered effects.
        for ((parameter, path, kind), &support) in &callee.envelope {
            let Some(&actual) = call.args.get(*parameter) else {
                return Err(self
                    .checker
                    .diagnostics
                    .internal_error("Sparse call argument is missing"));
            };
            let node = *nodes.entry(support).or_insert_with(|| {
                let node = self.site(call.site);
                self.call_components.push((call.site, support, node));
                node
            });
            self.demand_value(actual, path, *kind, node, call.site);
        }
        for (&support, observations) in &callee.observations {
            if let Some(&node) = nodes.get(&support) {
                for &predicate in &observations.identities {
                    self.project_local_call_guard(call, callee, node, predicate);
                }
            }
        }
        Ok(())
    }

    fn project_local_call_guard(
        &mut self,
        call: &IndexedCall<'_>,
        callee: &SparseFunction,
        node: usize,
        predicate: Predicate,
    ) {
        let Predicate::Equal(IdentityKind::Allocation, left, right) = predicate else {
            unreachable!("structural guards observe allocation equality");
        };
        let pair = (self.guard_group(), self.guard_group());
        self.projected_guard_pairs.push(pair);
        self.has_call_guards = true;
        for (port, group) in [(left, pair.0), (right, pair.1)] {
            let EntryPort::Value { parameter, path } = &callee.ports[port.0 as usize] else {
                unreachable!("allocation predicate requires a value port");
            };
            self.demand_value(
                call.args[*parameter],
                path,
                DemandKind::Guard(group),
                node,
                call.site,
            );
        }
    }

    fn ordered_forwarding(&self, acyclic: bool) -> Option<ForwardedCall<'a>> {
        let [call] = self.snapshot.calls.as_slice() else {
            return None;
        };
        let function = self.snapshot.function;
        if !acyclic || self.snapshot.blocks.as_slice() != [function.entry] {
            return None;
        }
        let module = self.checker.module;
        let entry = &module.blocks[self.checker.block_index_by_id[&function.entry]];
        ordered_forward_call(module, function, entry)?;
        if self
            .call_operand_schedule(call)
            .is_some_and(|site| site.stages().next().is_some())
        {
            return None;
        }

        let summary = self.checker.call_signatures().summary(call.target)?;
        let descriptor = match call.target {
            CallTarget::Local(id) => self.callees.get(id)?.ordered_descriptor()?,
            target => {
                let descriptor = module.ordered_call_descriptors.get(target)?;
                if !descriptor.provider.matches_target(target) {
                    return None;
                }
                summary.return_alias.facts()?;
                descriptor
            }
        };
        if !descriptor.is_write_only()
            || summary
                .return_alias
                .facts()
                .is_some_and(|facts| facts.validate_ordered_binding(descriptor).is_err())
        {
            return None;
        }

        let parameters = &self.checker.public_call_summaries[&function.id].parameters;
        let mut seen = vec![false; parameters.len()];
        let mut formals = InlineVec::Empty;
        for (&actual, callee) in call.args.iter().zip(&summary.parameters) {
            let root = whole_forward_actual(&module.expressions, actual)?;
            let &formal = self.parameter_indices.get(&root)?;
            if parameters[formal].access != callee.access
                || std::mem::replace(&mut seen[formal], true)
            {
                return None;
            }
            formals.push(formal);
        }
        Some(ForwardedCall {
            descriptor,
            formals,
        })
    }

    fn collect_forwarded_roots(
        &mut self,
        forwarded: &ForwardedCall<'_>,
    ) -> Result<(), BorrowCheckError> {
        let call = &self.snapshot.calls[0];
        // One real call acquires all operands together. Its pure streams
        // write distinct cells across supports and share that one predecessor.
        let node = self.site(call.site);
        for stream in &*forwarded.descriptor.streams {
            self.call_components
                .push((call.site, stream.support(), node));
        }
        if let CallTarget::Local(target) = call.target {
            let callee = &self.callees[target];
            let ordered_nodes = forwarded
                .descriptor
                .streams
                .iter()
                .map(|stream| (stream.support(), node))
                .collect();
            self.project_local_call_roots(call, callee, ordered_nodes)?;
        } else {
            for &actual in call.args {
                let route = self.supports.insert();
                self.demand_value(actual, &[], DemandKind::Route, route, call.site);
            }
            for (_, formal, holder, field) in forwarded.cells() {
                let place = IndexedPlace {
                    local: self.snapshot.function.params[formal],
                    path: join_selectors(holder, &[field]),
                };
                self.demand_place(place, DemandKind::Cell, node, call.site);
            }
        }
        Ok(())
    }

    fn forwarded_ordered_candidates(&self, forwarded: &ForwardedCall<'_>) -> Vec<OrderedWrite> {
        let projected: FxHashMap<_, _> = forwarded
            .cells()
            .map(|(port, parameter, path, field)| {
                let holder = self.port_index[&EntryPort::Value {
                    parameter,
                    path: path.into(),
                }];
                (port, self.port_index[&EntryPort::Edge(holder, field)])
            })
            .collect();
        forwarded
            .descriptor
            .streams
            .iter()
            .flat_map(OrderedStream::operations)
            .map(|(port, fresh)| OrderedWrite {
                target: projected[&port],
                fresh: fresh.cloned(),
            })
            .collect()
    }

    fn observe(&mut self, observation: Observation, node: usize, before: IndexedSite) {
        match observation {
            Observation::Place(place, kind) => {
                let place = self.place_path(place, &[]);
                self.demand_place(place, kind, node, before);
            }
            Observation::Value(value) => {
                self.demand_value(value, &[], DemandKind::Value, node, before)
            }
        }
    }

    /// Freeze operations and prove that writes cannot change a receiver prefix
    /// before removing the writer pairs that ordinary snapshots require.
    fn ordered_write_candidates(&self) -> Option<Vec<OrderedWrite>> {
        if !self
            .written_selectors
            .values()
            .any(|writers| writers.len() > 1)
        {
            return None;
        }
        let module = self.checker.module;
        let function = self.snapshot.function;
        let block = &module.blocks[self.checker.block_index_by_id[&function.entry]];
        let mut inbound = false;
        self.transfer
            .visit_predecessor_edges(function.entry, |_, _| inbound = true);
        if inbound || self.snapshot.blocks.as_slice() != [function.entry] {
            #[cfg(feature = "benchmark_counters")]
            add_frontend_counter(FrontendCounter::BorrowOrderedRefusedShape, 1);
            return None;
        }
        if self.snapshot.calls.iter().any(|call| {
            matches!(call.target, CallTarget::Generated(identity)
                if !module.ordered_void_helpers.contains_key(identity.as_ref()))
        }) {
            #[cfg(feature = "benchmark_counters")]
            add_frontend_counter(FrontendCounter::BorrowOrderedRefusedHelper, 1);
            return None;
        }
        if !may_order_stable_writes(module, function, block, |identity| {
            module.ordered_void_helpers.contains_key(identity)
        }) || self.snapshot.calls.iter().any(|call| {
            self.call_operand_schedule(call)
                .is_some_and(|site| site.stages().next().is_some())
        }) {
            #[cfg(feature = "benchmark_counters")]
            add_frontend_counter(FrontendCounter::BorrowOrderedRefusedShape, 1);
            return None;
        }
        let parameters = &self.checker.public_call_summaries[&function.id].parameters;
        let expressions = &module.expressions;
        // The helper still runs with its original operands. Admit only
        // unstaged whole shared formal loads, with no type/route incidence
        // connecting a helper operand to a writer's allocation.
        for (position, call) in self.snapshot.calls.iter().enumerate() {
            for (operand, &actual) in call.args.iter().enumerate() {
                let safe = !self.call_contracts[position].is_mutable(operand)
                    && matches!(expressions.expression(actual).kind, HirExpressionKind::Load(place)
                        if place.projections.is_empty()
                            && self.parameter_indices.get(&place.root).is_some_and(|&parameter|
                                parameters[parameter].access == PublicCallParameterAccess::Shared))
                    && self.call_inputs[&position][operand].keys().all(|ty| {
                        #[cfg(feature = "benchmark_counters")]
                        add_frontend_counter(FrontendCounter::BorrowOrderedRouteComparisons, 1);
                        !self.holders_by_type.contains_key(ty)
                    });
                if !safe {
                    #[cfg(feature = "benchmark_counters")]
                    add_frontend_counter(FrontendCounter::BorrowOrderedRefusedIncidence, 1);
                    return None;
                }
            }
        }
        // Reject non-writer observations and entry presentations that would
        // change authority. Fresh stores also need a separate prefix check.
        for (key, writers) in &self.written_selectors {
            let holders = &self.selector_index[key];
            #[cfg(feature = "benchmark_counters")]
            add_frontend_counter(
                FrontendCounter::BorrowOrderedRouteComparisons,
                holders.len(),
            );
            // Cross-formal nested equality can change authority: the
            // validation seed marks those shared allocations read-only.
            // Whole mutable roots are exclusive at the ABI instead.
            let mut nested_formal = None;
            let shares_nested_authority = writers.iter().any(|&port| {
                matches!(&self.ports[port.0 as usize], EntryPort::Value { parameter, path }
                    if !path.is_empty() && nested_formal.replace(*parameter).is_some_and(|first| first != *parameter))
            });
            if shares_nested_authority || !holders.keys().eq(writers) {
                #[cfg(feature = "benchmark_counters")]
                add_frontend_counter(FrontendCounter::BorrowOrderedRefusedIncidence, 1);
                return None;
            }
        }
        let mut fresh_layouts = FxHashMap::default();
        let mut fresh_values = FxHashSet::default();
        let mut fresh_destinations = FxHashSet::default();
        let routes = self
            .snapshot
            .writes
            .iter()
            .map(|&(site, place, source)| {
                let parameter = *self.parameter_indices.get(&place.root)?;
                if parameters[parameter].access != PublicCallParameterAccess::Mutable
                    || !self.snapshot.uses_entry_binding(place.root, site)
                {
                    return None;
                }
                let Some(Input::Value(value)) = source else {
                    return None;
                };
                let place = self.place_path(place, &[]);
                let (&field, prefix) = place.path.split_last()?;
                let mut ty = self.checker.local_types[&place.local];
                let mut holder_ty = ty;
                for &selector in place.path.as_ref() {
                    #[cfg(feature = "benchmark_counters")]
                    add_frontend_counter(FrontendCounter::BorrowOrderedRouteComparisons, 1);
                    if !matches!(selector, CallField::Field(_))
                        || !is_heap(self.checker, ty).ok()?
                    {
                        return None;
                    }
                    holder_ty = ty;
                    ty = selector.type_child(ty, self.checker.type_environment)?;
                }
                let expression = expressions.expression(value);
                if ty != expression.ty {
                    return None;
                }
                let fresh = if is_heap(self.checker, ty).ok()? {
                    // A standalone fresh store would need a snapshot graph.
                    // Don't remove any pairs unless every fresh edit has an ordered owner.
                    let destination = (holder_ty, field);
                    if self.written_selectors.get(&destination)?.len() < 2
                        || !fresh_values.insert(value)
                    {
                        return None;
                    }
                    let recipe = self.ordered_fresh_recipe(value, ty, &mut fresh_layouts)?;
                    fresh_destinations.insert(destination);
                    Some(recipe)
                } else {
                    independent_scalar_literal(expressions, value).then_some(())?;
                    None
                };
                let holder = *self.port_index.get(&EntryPort::Value {
                    parameter,
                    path: prefix.into(),
                })?;
                let edge = *self.port_index.get(&EntryPort::Edge(holder, field))?;
                Some(OrderedWrite {
                    target: edge,
                    fresh,
                })
            })
            .collect::<Option<Vec<_>>>();
        // No prefix may cross a fresh write, even through a differently
        // spelled formal or a scalar snapshot sibling.
        if !fresh_destinations.is_empty()
            && self.snapshot.writes.iter().any(|&(_, place, _)| {
                let place = self.place_path(place, &[]);
                let mut ty = self.checker.local_types[&place.local];
                let Some((_, prefix)) = place.path.split_last() else {
                    return false;
                };
                for &selector in prefix {
                    #[cfg(feature = "benchmark_counters")]
                    add_frontend_counter(FrontendCounter::BorrowOrderedRouteComparisons, 1);
                    if fresh_destinations.contains(&(ty, selector)) {
                        return true;
                    }
                    let Some(child) = selector.type_child(ty, self.checker.type_environment) else {
                        return true;
                    };
                    ty = child;
                }
                false
            })
        {
            #[cfg(feature = "benchmark_counters")]
            add_frontend_counter(FrontendCounter::BorrowOrderedRefusedIncidence, 1);
            return None;
        }
        #[cfg(feature = "benchmark_counters")]
        if routes.is_none() {
            add_frontend_counter(FrontendCounter::BorrowOrderedRefusedRoute, 1);
        }
        routes
    }

    fn ordered_fresh_recipe(
        &self,
        value: HirValueId,
        ty: TypeId,
        layouts: &mut FxHashMap<TypeId, Arc<OrderedFreshRecipe>>,
    ) -> Option<Arc<OrderedFreshRecipe>> {
        #[cfg(feature = "benchmark_counters")]
        add_frontend_counter(FrontendCounter::BorrowOrderedFreshRecipeVisits, 1);
        let module = self.checker.module;
        let expressions = &module.expressions;
        let HirExpressionKind::StructConstruct { struct_id, fields } =
            expressions.expression(value).kind
        else {
            return None;
        };
        let constructor = module.structs.get(struct_id.0 as usize)?;
        if constructor.id != struct_id || constructor.frontend_type_id != ty {
            return None;
        }
        let declared = self.checker.type_environment.fields_for(ty)?;
        let fields = expressions.struct_fields(fields);
        if fields.len() != declared.len() {
            return None;
        }
        let mut seen = SmallSet::Empty;
        for &(field, value) in fields {
            let CallField::Field(ordinal) = *self.field_ordinals.get(&field)? else {
                return None;
            };
            let ty = declared.get(ordinal as usize)?.type_id;
            if constructor.fields.get(ordinal as usize)?.id != field
                || seen.as_slice().contains(&ordinal)
                || expressions.expression(value).ty != ty
                || is_heap(self.checker, ty).ok()?
                || !independent_scalar_literal(expressions, value)
            {
                return None;
            }
            seen.insert(ordinal);
        }
        let recipe = match layouts.entry(ty) {
            Entry::Occupied(recipe) => recipe.into_mut(),
            Entry::Vacant(entry) => entry.insert(Arc::new(OrderedFreshRecipe {
                allocation: self.checker.project_type(ty)?,
                fields: declared
                    .iter()
                    .map(|field| self.checker.project_type(field.type_id))
                    .collect::<Option<_>>()?,
            })),
        };
        Some(Arc::clone(recipe))
    }

    fn ordered_provider(&self) -> OrderedProvider {
        let module = self.checker.module;
        let id = self.snapshot.function.id;
        if let Some((key, _)) = module
            .function_ids_by_generated
            .iter()
            .find(|(_, value)| **value == id)
        {
            OrderedProvider::Generated(key.clone())
        } else if let Some((key, _)) = module
            .function_ids_by_origin
            .iter()
            .find(|(_, value)| **value == id)
        {
            OrderedProvider::Public(key.clone())
        } else if let Some((key, _)) = module
            .function_ids_by_private_origin
            .iter()
            .find(|(_, value)| **value == id)
        {
            OrderedProvider::Private(key.clone())
        } else {
            OrderedProvider::Local(id)
        }
    }

    // These incidences conservatively couple supports. Admitting a resolved
    // presentation uses the transfer's typed footprint overlap, not these buckets.
    fn connect_compatibility(
        &mut self,
        ordered: bool,
        forwarded: bool,
    ) -> (Vec<Predicate>, Vec<Predicate>, Vec<PortId>) {
        let mut guards = BTreeSet::new();
        let mut reach_holders = BTreeMap::<usize, BTreeSet<(TypeId, PortId)>>::new();
        for (group, ty, port) in std::mem::take(&mut self.guard_candidates) {
            reach_holders.entry(group).or_default().insert((ty, port));
        }
        // A local call projects existing guard pairs, not the clique of
        // every guard in its (possibly control-coupled) support.
        for (left, right) in std::mem::take(&mut self.projected_guard_pairs) {
            let left = reach_holders.remove(&left);
            let right = reach_holders.remove(&right);
            for &(ty, first) in left.iter().flatten() {
                for &(_, second) in right.iter().flatten().filter(|(peer, _)| *peer == ty) {
                    if first != second {
                        guards.insert(Predicate::Equal(
                            IdentityKind::Allocation,
                            first.min(second),
                            first.max(second),
                        ));
                    }
                }
            }
        }
        // Control dependencies may join the execution supports. They do
        // not create identity observations between unrelated call sites.
        for holders in reach_holders.into_values() {
            let mut holders = holders.iter().peekable();
            while let Some(&(ty, first)) = holders.next() {
                for &(_, second) in holders.clone().take_while(|(peer, _)| *peer == ty) {
                    guards.insert(Predicate::Equal(IdentityKind::Allocation, first, second));
                }
            }
        }
        let mut call_guards: Vec<_> = guards.iter().copied().collect();
        let mut ordered_holders = Vec::new();
        for (ty, mut terminals) in std::mem::take(&mut self.terminals_by_type) {
            if let Some(edges) = self.edges_by_value_type.get(&ty) {
                for (&edge, incidences) in edges {
                    terminals.insert(edge);
                    for &site in incidences {
                        count_index_work!(self.counts.support_candidates += 1);
                        self.supports.couple(self.port_nodes[edge.0 as usize], site);
                    }
                }
            }
            self.supports.couple_ports(
                &terminals,
                &self.port_nodes,
                #[cfg(any(test, feature = "benchmark_counters"))]
                &mut self.counts,
            );
        }
        for wrappers in self.wrappers_by_type.values() {
            self.supports.couple_ports(
                wrappers,
                &self.port_nodes,
                #[cfg(any(test, feature = "benchmark_counters"))]
                &mut self.counts,
            );
        }
        for (key, writers) in &self.written_selectors {
            let holders = &self.selector_index[key];
            let mut candidates = holders.iter();
            let Some((&first, first_sites)) = candidates.next() else {
                continue;
            };
            let first_site = first_sites[0];
            // An exact selector shared by reads and writes is also a
            // dependency when there is just one observed holder.
            for &site in &first_sites[1..] {
                count_index_work!(self.counts.support_candidates += 1);
                self.supports.couple(first_site, site);
            }
            if holders.len() == 1 {
                continue;
            }
            let first_holder = self.port_nodes[first.0 as usize];
            count_index_work!(self.counts.support_candidates += 1);
            self.supports.couple(first_holder, first_site);
            for (&port, sites) in candidates {
                count_index_work!(self.counts.compatibility_candidates += 1);
                let holder_node = self.port_nodes[port.0 as usize];
                count_index_work!(self.counts.support_candidates += 1);
                self.supports.couple(first_holder, holder_node);
                for &site in sites {
                    count_index_work!(self.counts.support_candidates += 1);
                    self.supports.couple(holder_node, site);
                }
            }
            if ordered {
                // The couplings above still own the entire support. Only
                // the writer-snapshot extraction pairs cease to be needed.
                ordered_holders.push(first);
                #[cfg(feature = "benchmark_counters")]
                add_frontend_counter(
                    FrontendCounter::BorrowOrderedRemovedExtractionPairs,
                    writers.len() * (holders.len() - 1) / 2,
                );
                if forwarded {
                    // True alias alternatives between nested holders of one
                    // formal still belong to mandatory validation. Never
                    // form pairs between the ABI-exclusive root formals.
                    let mut nested = BTreeMap::<_, InlineVec<PortId>>::new();
                    for &holder in holders.keys() {
                        if let EntryPort::Value { parameter, path } = &self.ports[holder.0 as usize]
                            && !path.is_empty()
                        {
                            nested
                                .entry(*parameter)
                                .or_insert(InlineVec::Empty)
                                .push(holder);
                        }
                    }
                    for holders in nested.into_values() {
                        for (index, &first) in holders.iter().enumerate() {
                            for &second in &holders[index + 1..] {
                                let guard =
                                    Predicate::Equal(IdentityKind::Allocation, first, second);
                                if guards.insert(guard) {
                                    call_guards.push(guard);
                                }
                            }
                        }
                    }
                }
                continue;
            }
            for &writer in writers {
                for &other in holders.keys() {
                    if writer != other {
                        guards.insert(Predicate::Equal(
                            IdentityKind::Allocation,
                            writer.min(other),
                            writer.max(other),
                        ));
                    }
                }
            }
        }
        let mut remaining = Vec::new();
        for (ty, mut compatible) in std::mem::take(&mut self.wide_reach) {
            // An unknown write can affect a reached child as well as its root.
            // Couple the compatible set without pairing the roots or building
            // a concrete occurrence graph.
            let mut seen = FxHashSet::default();
            remaining.push(ty);
            while let Some(ty) = remaining.pop() {
                count_index_work!(self.counts.reach_incidences += 1);
                if !seen.insert(ty) {
                    continue;
                }
                if let Some(holders) = self.holders_by_type.get(&ty) {
                    count_index_work!(self.counts.reach_incidences += holders.len());
                    for (&holder, sites) in holders {
                        compatible.insert(holder);
                        for &site in sites {
                            count_index_work!(self.counts.support_candidates += 1);
                            self.supports
                                .couple(self.port_nodes[holder.0 as usize], site);
                        }
                    }
                }
                let result: Result<(), std::convert::Infallible> =
                    CallField::for_each_child(ty, self.checker.type_environment, |_, child| {
                        remaining.push(child);
                        Ok(())
                    });
                match result {
                    Ok(()) => {}
                    Err(never) => match never {},
                }
            }
            if let Some(first) = compatible.first() {
                for port in compatible.iter().skip(1) {
                    #[cfg(any(test, feature = "benchmark_counters"))]
                    {
                        self.counts.compatibility_candidates += 1;
                        self.counts.support_candidates += 1;
                    }
                    self.supports.couple(
                        self.port_nodes[first.0 as usize],
                        self.port_nodes[port.0 as usize],
                    );
                }
            }
        }
        (guards.into_iter().collect(), call_guards, ordered_holders)
    }

    // A mutable entry root needs exclusive access to its referent. Another
    // operand cannot read that allocation even through a projected edge.
    fn abi_excludes_equal_entries(&self, left: &EntryPort, right: &EntryPort) -> bool {
        let EntryPort::Value {
            parameter: left,
            path: left_path,
        } = left
        else {
            unreachable!("allocation identity uses entry value coordinates");
        };
        let EntryPort::Value {
            parameter: right,
            path: right_path,
        } = right
        else {
            unreachable!("allocation identity uses entry value coordinates");
        };
        let parameters = &self.checker.public_call_summaries[&self.snapshot.function.id].parameters;
        left != right
            && [(left, left_path), (right, right_path)]
                .into_iter()
                .any(|(&parameter, path)| {
                    path.is_empty()
                        && parameters[parameter].access == PublicCallParameterAccess::Mutable
                })
    }

    fn validation_value_port(&mut self, entry: &EntryPort) -> PortId {
        let EntryPort::Value { parameter, path } = entry else {
            unreachable!("identity endpoints are value ports");
        };
        // The projection's named prefixes define its congruence even when
        // only the endpoint is observed by sparse publication.
        for depth in 0..path.len() {
            self.port(
                EntryPort::Value {
                    parameter: *parameter,
                    path: path[..depth].into(),
                },
                None,
            );
        }
        self.port(entry.clone(), None)
    }

    fn validation_access_guards(&mut self) -> Vec<Predicate> {
        let mut guards = BTreeSet::new();
        for sites in std::mem::take(&mut self.validation_accesses).into_values() {
            let mut endpoints = InlineVec::Empty;
            for (writer, writes) in sites.iter().filter(|(_, sites)| !sites.writers.is_empty()) {
                for (reader, reads) in sites.iter().filter(|(_, sites)| !sites.readers.is_empty()) {
                    if writer == reader || self.abi_excludes_equal_entries(writer, reader) {
                        continue;
                    }
                    let left = self.validation_value_port(writer);
                    let right = self.validation_value_port(reader);
                    guards.insert(Predicate::Equal(
                        IdentityKind::Allocation,
                        left.min(right),
                        left.max(right),
                    ));
                    endpoints.push((left, &writes.writers));
                    endpoints.push((right, &reads.readers));
                }
            }
            for (port, nodes) in endpoints {
                for &node in nodes.iter() {
                    self.couple(self.port_nodes[port.0 as usize], node);
                }
            }
        }
        guards.into_iter().collect()
    }

    fn validation_acquisition_guards(&mut self, pairs: BTreeSet<(usize, usize)>) -> Vec<Predicate> {
        let mut guards = BTreeSet::new();
        let routes = std::mem::take(&mut self.acquisition_routes);
        for (left, right) in pairs {
            let left_routes = &routes[&left];
            let right_routes = &routes[&right];
            for (ty, a) in &left_routes.by_type {
                let Some(b) = right_routes.by_type.get(ty) else {
                    continue;
                };
                for (a_field, a) in a {
                    for (b_field, b) in b {
                        // Distinct cells of one holder remain disjoint unless
                        // one acquisition also touches the holder's contents.
                        if a_field.is_some() && b_field.is_some() && a_field != b_field
                            || a == b
                            || self.abi_excludes_equal_entries(a, b)
                        {
                            continue;
                        }
                        let left = self.validation_value_port(a);
                        let right = self.validation_value_port(b);
                        self.couple(self.port_nodes[left.0 as usize], left_routes.node);
                        self.couple(self.port_nodes[right.0 as usize], right_routes.node);
                        guards.insert(Predicate::Equal(
                            IdentityKind::Allocation,
                            left.min(right),
                            left.max(right),
                        ));
                    }
                }
            }
        }
        guards.into_iter().collect()
    }

    /// Omit equality of replaced input payloads, not equality of their cells.
    /// The ordered ABI writes only the named cells and cannot retain or read
    /// their old payloads. Across distinct mutable formals, entry seeding can
    /// share those payloads only read-only, so no writable acquisition reaches
    /// them. No other operand can name a member of this leaf cohort.
    fn prune_forwarded_preimage_guards(
        &mut self,
        writes: &[OrderedWrite],
        guards: &mut Vec<Predicate>,
        acquisitions: std::ops::Range<usize>,
    ) {
        if acquisitions.is_empty() || writes.len() < 2 || writes[0].fresh.is_none() {
            return;
        }
        let function = self.snapshot.function;
        let parameters = &self.checker.public_call_summaries[&function.id].parameters;
        if self.ports.iter().any(|port| {
            matches!(*port, EntryPort::Wrapper(parameter)
                if parameters[parameter].access == PublicCallParameterAccess::Mutable
                    && !self.derivation_only_wrappers.contains(&parameter))
        }) {
            return;
        }
        let types = self.checker.type_environment;
        let scalar = |ty| {
            classify_hir_type(ty, types).is_ok_and(|shape| !shape.has_in_place_mutation_surface())
        };
        let mut destinations = vec![None; parameters.len()];
        let mut payload = None;
        for write in writes {
            let EntryPort::Edge(holder, field @ CallField::Field(ordinal)) =
                self.ports[write.target.0 as usize]
            else {
                return;
            };
            let EntryPort::Value { parameter, path } = &self.ports[holder.0 as usize] else {
                return;
            };
            if write.fresh.is_none()
                || !path.is_empty()
                || parameters[*parameter].access != PublicCallParameterAccess::Mutable
                || destinations[*parameter].replace(field).is_some()
            {
                return;
            }
            let holder = self.checker.local_types[&function.params[*parameter]];
            let Some(fields) = types.fields_for(holder) else {
                return;
            };
            let Some(leaf) = fields.get(ordinal as usize).map(|field| field.type_id) else {
                return;
            };
            if payload.is_some_and(|payload| payload != leaf)
                || fields
                    .iter()
                    .enumerate()
                    .any(|(index, field)| index != ordinal as usize && !scalar(field.type_id))
            {
                return;
            }
            payload = Some(leaf);
        }
        let payload = payload.expect("nonempty fresh destinations");
        if !matches!(types.get(payload), Some(TypeDefinition::Custom(structure))
            if structure.is_field_only()
                && structure.generic_parameters.is_none()
                && structure.fields.iter().all(|field| scalar(field.type_id)))
        {
            return;
        }
        for (&local, destination) in function.params.iter().zip(&destinations) {
            if destination.is_none()
                && self
                    .typed_routes(self.checker.local_types[&local])
                    .contains_key(&payload)
            {
                return;
            }
        }
        let preimage = |port: PortId| {
            matches!(&self.ports[port.0 as usize], EntryPort::Value { parameter, path }
                if matches!(path.as_ref(), [field] if destinations[*parameter] == Some(*field)))
        };
        let mut position = 0;
        // A competing observation or an acquisition crossing the cohort
        // boundary keeps the entire basis. Preserve every unrelated guard.
        if guards.iter().enumerate().any(|(position, &predicate)| {
            let Predicate::Equal(kind, left, right) = predicate else {
                unreachable!("validation guards observe equality");
            };
            let (left, right) = (preimage(left), preimage(right));
            (left || right)
                && (!acquisitions.contains(&position)
                    || !left
                    || !right
                    || kind != IdentityKind::Allocation)
        }) {
            return;
        }
        guards.retain(|&predicate| {
            let Predicate::Equal(_, left, _) = predicate else {
                unreachable!("validation guards observe equality");
            };
            let keep = !acquisitions.contains(&position) || !preimage(left);
            position += 1;
            keep
        });
    }

    fn connect_local_accesses(&mut self) {
        // A local can carry a fresh component that has no entry port. A
        // whole-value observation must still be coupled to writes beneath it.
        for ((place, demand), local) in &self.local_nodes {
            let related = if demand.writes() {
                [
                    DemandKind::Value,
                    DemandKind::Reach(ReachKind::Referent),
                    DemandKind::Reach(ReachKind::EntryStructure),
                ]
            } else {
                [
                    DemandKind::Cell,
                    DemandKind::Retarget,
                    DemandKind::Reach(ReachKind::EntryStructure),
                ]
            };
            for end in 0..=place.path.len() {
                let mut key = (
                    IndexedPlace {
                        local: place.local,
                        path: place.path[..end].into(),
                    },
                    *demand,
                );
                for demand in related {
                    key.1 = demand;
                    count_index_work!(self.counts.access_incidences += 1);
                    if let Some(dependent) = self.local_nodes.get(&key) {
                        count_index_work!(self.counts.support_candidates += 1);
                        self.supports.couple(local.node, dependent.node);
                    }
                }
            }
        }
    }

    fn collect_result_sources(&mut self) -> BTreeMap<StructuralOutput, ResultSources> {
        let checker = self.checker;
        let expressions = &checker.module.expressions;
        let mut sources = BTreeMap::<_, ResultSources>::new();
        let mut visited = FxHashSet::default();
        let mut work = Vec::new();
        let mut seeds: Vec<_> = self
            .snapshot
            .returns
            .iter()
            .flat_map(|&(site, error, values)| {
                values
                    .iter()
                    .enumerate()
                    .map(move |(slot, &returned)| (site, error, slot, returned))
            })
            .map(|(site, error, slot, returned)| {
                (
                    StructuralOutput::Result((error, slot)),
                    expressions.expression(returned).ty,
                    ResultDemand::Value(returned, Box::default()),
                    Box::default(),
                    site,
                )
            })
            .collect();
        for (parameter, &local) in self.snapshot.function.params.iter().enumerate() {
            let place = IndexedPlace {
                local,
                path: Box::default(),
            };
            let ty = self.checker.local_types[&local];
            self.visit_stored_sources(&place, |_, site, demand, path| {
                seeds.push((
                    StructuralOutput::Store(parameter),
                    ty,
                    demand,
                    path.into(),
                    site,
                ));
            });
        }
        for (boundary, result_type, input, path, site) in seeds {
            work.push((input, path, site));
            while let Some((demand, output, before)) = work.pop() {
                count_index_work!(self.counts.reverse_visits += 1);
                let (input_type, input, definitions, leaf) = match &demand {
                    ResultDemand::Value(value, input) => {
                        (expressions.expression(*value).ty, input, None, false)
                    }
                    ResultDemand::Place(place) => {
                        let definitions = self.snapshot.definitions.get(&place.local);
                        (
                            self.checker.local_types[&place.local],
                            &place.path,
                            definitions,
                            definitions.is_none() && !self.stores.contains_key(&place.local),
                        )
                    }
                };
                if self.finite_prefix(input_type, input) != input.len()
                    || self.finite_prefix(result_type, &output) != output.len()
                    || (!leaf
                        && !visited.insert((boundary, demand.clone(), output.clone(), before)))
                {
                    continue;
                }
                match demand {
                    ResultDemand::Place(place) => {
                        let parameter = self.parameter_indices.get(&place.local).copied();
                        let reaching = if leaf {
                            // Entry leaves have no predecessor work to deduplicate.
                            InlineVec::Empty
                        } else {
                            self.visit_stored_sources(&place, |builder, site, demand, tail| {
                                if builder.store_may_precede(site, before) {
                                    work.push((demand, join_selectors(&output, tail), site));
                                }
                            });
                            self.place_writers(
                                place.local,
                                before,
                                definitions,
                                parameter.is_some(),
                            )
                        };
                        let entry = leaf || reaching.contains(&ReachingDefinition::Entry);
                        for writer in reaching {
                            let ReachingDefinition::Input(site, input) = writer else {
                                continue;
                            };
                            let site = site.operation;
                            count_index_work!(self.counts.reverse_visits += 1);
                            if let Some(actual) = input.predecessor(&place.path) {
                                work.push((actual, output.clone(), site));
                            } else if let Input::CallResult(position, slot) = input {
                                let call = &self.snapshot.calls[position];
                                if slot == Some(0)
                                    && let Some(receiver) = call_member_result(call.target)
                                {
                                    work.push((
                                        ResultDemand::Value(
                                            call.args[receiver],
                                            join_selectors(&[CallField::Elem], &place.path),
                                        ),
                                        output.clone(),
                                        call.site,
                                    ));
                                } else if matches!(
                                    self.call_contracts[position].returns(),
                                    CallReturns::Summary(_)
                                ) {
                                    self.visit_result_routes(
                                        position,
                                        slot,
                                        &place,
                                        |_, actual, source, output_tail, input_tail| {
                                            work.push((
                                                ResultDemand::Value(
                                                    actual,
                                                    join_selectors(&source.input, input_tail),
                                                ),
                                                join_selectors(&output, output_tail),
                                                site,
                                            ));
                                        },
                                    );
                                }
                            }
                        }
                        if entry && let Some(parameter) = parameter {
                            sources
                                .entry(boundary)
                                .or_default()
                                .0
                                .entry(output)
                                .or_default()
                                .insert(ResultSource {
                                    parameter,
                                    input: place.path,
                                });
                        }
                    }
                    ResultDemand::Value(value, input) => {
                        match self.value_predecessor(value, &input) {
                            ValuePredecessor::Load(place) => {
                                work.push((ResultDemand::Place(place), output, before))
                            }
                            ValuePredecessor::Selected(source, input) => {
                                work.push((ResultDemand::Value(source, input), output, before));
                            }
                            ValuePredecessor::Construction => {
                                let selected = input.split_first();
                                self.visit_constructed_children(
                                    value,
                                    selected.map(|(&selector, _)| selector),
                                    |_, selector, child| {
                                        let (input, output) = if let Some((_, tail)) = selected {
                                            (tail.into(), output.clone())
                                        } else {
                                            (Box::default(), join_selectors(&output, &[selector]))
                                        };
                                        work.push((
                                            ResultDemand::Value(child, input),
                                            output,
                                            before,
                                        ));
                                    },
                                );
                            }
                            ValuePredecessor::Copy(_) | ValuePredecessor::None => {}
                        }
                    }
                }
            }
        }
        sources
    }

    // The indexing marginal includes possibly aliasing projected stores. A
    // non-recurring block cannot observe one of its own later operations.
    fn store_may_precede(&self, site: IndexedSite, before: IndexedSite) -> bool {
        site.0 != before.0
            || site.1 < before.1
            || self.transfer.recurring.contains(&BlockId(site.0))
    }

    fn finite_prefix(&mut self, mut ty: TypeId, path: &[CallField]) -> usize {
        self.path_ancestors.clear();
        let mut in_family = false;
        for (index, &selector) in path.iter().enumerate() {
            if self.path_ancestors.contains(&ty) {
                return index;
            }
            let Some(child) = selector.type_child(ty, self.checker.type_environment) else {
                return index;
            };
            if !in_family && selector.is_collapsed() {
                // The typed family keeps its own finite child layout, even
                // when its root repeats a named ancestor outside the family.
                in_family = true;
                self.path_ancestors.clear();
            } else if index + 1 != path.len() {
                self.path_ancestors.push(ty);
            }
            ty = child;
        }
        path.len()
    }

    fn canonicalize_ports(
        &mut self,
        guards: &mut [Predicate],
        validation_guards: &mut [Predicate],
        ordered_writes: &mut [OrderedWrite],
        ordered_holders: &mut [PortId],
    ) {
        if self.ports.windows(2).all(|ports| ports[0] < ports[1]) {
            return;
        }
        let mut indexed: Vec<_> = std::mem::take(&mut self.ports)
            .into_iter()
            .enumerate()
            .collect();
        indexed.sort_unstable_by(|left, right| left.1.cmp(&right.1));
        let mut ids = vec![PortId(0); indexed.len()];
        for (new, (old, _)) in indexed.iter().enumerate() {
            ids[*old] = PortId(new as u32);
        }
        let edges = indexed.partition_point(|(_, port)| !matches!(port, EntryPort::Edge(..)));
        for (_, port) in &mut indexed[edges..] {
            let EntryPort::Edge(holder, _) = port else {
                unreachable!("edge port partition")
            };
            *holder = ids[holder.0 as usize];
        }
        indexed[edges..].sort_unstable_by(|left, right| left.1.cmp(&right.1));
        for (new, (old, _)) in indexed.iter().enumerate().skip(edges) {
            ids[*old] = PortId(new as u32);
        }
        let old_nodes = std::mem::take(&mut self.port_nodes);
        self.port_nodes = indexed.iter().map(|(old, _)| old_nodes[*old]).collect();
        self.ports = indexed.into_iter().map(|(_, port)| port).collect();
        let map = |port: PortId| ids[port.0 as usize];
        for write in ordered_writes {
            write.target = map(write.target);
        }
        for port in ordered_holders {
            *port = map(*port);
        }
        for guard in guards.iter_mut().chain(validation_guards.iter_mut()) {
            let Predicate::Equal(kind, left, right) = *guard else {
                unreachable!("structural guards observe allocation equality");
            };
            let (left, right) = (map(left), map(right));
            *guard = Predicate::Equal(kind, left.min(right), left.max(right));
        }
        guards.sort_unstable();
        validation_guards.sort_unstable();
    }

    pub(super) fn finish(
        mut self,
        transfer: Rc<SparseTransferIndex>,
        dependencies_acyclic: bool,
        forwarded: Option<ForwardedCall<'_>>,
    ) -> SparseFunction {
        let boundary_sources = self.collect_result_sources();
        self.drain_demands();
        let mut ordered_writes = if let Some(forwarded) = &forwarded {
            Some(self.forwarded_ordered_candidates(forwarded))
        } else {
            self.ordered_write_candidates()
        };
        if forwarded.is_none() && ordered_writes.is_some() && !self.snapshot.calls.is_empty() {
            // Keep an independently owned reach/operand support for the
            // proved void helper; its checks still run in normal sparse replay.
            self.linear = true;
        }
        #[cfg(test)]
        let mut conditional = Vec::new();
        if self.linear {
            self.connect_linear_operands();
        } else {
            self.connect_control(
                #[cfg(test)]
                &mut conditional,
            );
        }
        self.drain_demands();
        self.connect_local_accesses();
        // Validation inherits the operational edges, but not compatibility
        // edges used solely to represent simultaneous storage snapshots.
        let sparse_nodes = self.supports.0.len();
        let mut validation_supports =
            (!self.snapshot.function.params.is_empty()).then(|| self.supports.clone());
        let (mut guards, call_guards, mut ordered_holders) =
            self.connect_compatibility(ordered_writes.is_some(), forwarded.is_some());
        #[cfg(feature = "benchmark_counters")]
        if forwarded.is_none() {
            add_frontend_counter(
                FrontendCounter::BorrowOrderedRetainedExtractionPairs,
                guards.len(),
            );
        }
        let mut validation_guards = Vec::new();
        if let Some(validation_supports) = &mut validation_supports {
            std::mem::swap(validation_supports, &mut self.supports);
            self.collect_validation_roots(&transfer);
            let acquisitions = self.validation_acquisitions(&transfer);
            self.drain_demands();
            validation_guards = self.validation_access_guards();
            let acquisition_start = validation_guards.len();
            validation_guards.extend(self.validation_acquisition_guards(acquisitions));
            let acquisitions = acquisition_start..validation_guards.len();
            std::mem::swap(validation_supports, &mut self.supports);
            // The shared port table also names validation-only coordinates,
            // but those coordinates cannot select a sparse operation.
            let end = self
                .port_nodes
                .iter()
                .max()
                .map_or(sparse_nodes, |node| node + 1);
            self.supports.0.extend(sparse_nodes..end);
            validation_guards.extend(call_guards.into_iter().filter(|predicate| {
                let Predicate::Equal(_, left, right) = *predicate else {
                    unreachable!()
                };
                !self.abi_excludes_equal_entries(
                    &self.ports[left.0 as usize],
                    &self.ports[right.0 as usize],
                )
            }));
            if forwarded.is_some()
                && matches!(self.snapshot.calls[0].target, CallTarget::Local(_))
                && let Some(writes) = &ordered_writes
            {
                self.prune_forwarded_preimage_guards(writes, &mut validation_guards, acquisitions);
            }
        }
        self.canonicalize_ports(
            &mut guards,
            &mut validation_guards,
            ordered_writes.as_deref_mut().unwrap_or_default(),
            &mut ordered_holders,
        );
        validation_guards.dedup();
        let linear_contracts = self.linear.then(|| {
            let parameters = &self.checker.public_call_summaries[&self.snapshot.function.id].parameters;
            let expressions = &self.checker.module.expressions;
            self.snapshot.calls.iter().enumerate().map(|(position, call)| {
                let scheduled = self.call_operand_schedule(call);
                let whole_shared_loads: Box<[_]> = call.args.iter().enumerate().map(|(index, &actual)| {
                    !self.call_contracts[position].is_mutable(index)
                        && scheduled.is_none_or(|site| site.stages().all(|stage|
                            stage.key.abi_slot as usize != index))
                        && matches!(expressions.expression(actual).kind, HirExpressionKind::Load(place)
                            if place.projections.is_empty()
                                && self.parameter_indices.get(&place.root).is_some_and(|&parameter|
                                    parameters[parameter].access == PublicCallParameterAccess::Shared))
                }).collect();
                let projected = self.projected_local_call(position);
                (whole_shared_loads, projected)
            }).collect::<Vec<_>>()
        });
        // Extraction visits wrappers in port order; validation visits formal positions.
        let tested_wrappers: Vec<_> = self
            .ports
            .iter()
            .enumerate()
            .filter_map(|(port, entry)| match *entry {
                EntryPort::Wrapper(parameter)
                    if !self.derivation_only_wrappers.contains(&parameter) =>
                {
                    Some((PortId(port as u32), parameter))
                }
                _ => None,
            })
            .collect();
        let mut validation_parameters: Vec<_> = tested_wrappers
            .iter()
            .filter_map(|&(_, parameter)| {
                let local = self.snapshot.function.params[parameter];
                transfer.mutable[transfer.local_indices[&local]].then_some(parameter)
            })
            .collect();
        validation_parameters.sort_unstable();
        validation_parameters.dedup();
        // Direct retargets must survive indexing. Forwarded roles come from the demand walk.
        #[cfg(debug_assertions)]
        for &(_, place, source) in &self.snapshot.writes {
            let Some(&parameter) = self.parameter_indices.get(&place.root) else {
                continue;
            };
            if transfer.mutable[transfer.local_indices[&place.root]]
                && whole_write_can_retarget(place, source, &self.checker.module.expressions)
            {
                debug_assert!(
                    validation_parameters.binary_search(&parameter).is_ok(),
                    "whole-formal write has no role demand: {:?}",
                    place.root,
                );
            }
        }
        let congruence = ProjectionCongruence::new(&self.ports);
        let mut validation = BTreeMap::<_, EntryObservations>::new();
        if let Some(validation_supports) = &mut validation_supports {
            let node = |port: PortId| self.port_nodes[port.0 as usize];
            let observed: FxHashSet<_> = validation_guards
                .iter()
                .flat_map(|predicate| {
                    let Predicate::Equal(_, left, right) = *predicate else {
                        unreachable!()
                    };
                    [left, right]
                })
                .collect();
            for &predicate in &validation_guards {
                let Predicate::Equal(_, left, right) = predicate else {
                    unreachable!()
                };
                validation_supports.couple(node(left), node(right));
                for port in [left, right] {
                    congruence.visit_ancestry(port, |kind, ancestor| {
                        if kind == IdentityKind::Allocation && observed.contains(&ancestor) {
                            validation_supports.couple(node(port), node(ancestor));
                        }
                    });
                }
            }
            for &(port, parameter) in &tested_wrappers {
                if validation_parameters.binary_search(&parameter).is_ok() {
                    validation
                        .entry(validation_supports.root(node(port)))
                        .or_default()
                        .wrappers
                        .push((port, parameter));
                }
            }
            for predicate in validation_guards {
                let Predicate::Equal(_, left, _) = predicate else {
                    unreachable!()
                };
                validation
                    .entry(validation_supports.root(node(left)))
                    .or_default()
                    .identities
                    .push(predicate);
            }
        }
        let mut validation: Vec<_> = validation.into_values().collect();
        validation.sort_unstable_by(|left, right| {
            (left.wrappers.as_slice(), left.identities.as_slice())
                .cmp(&(right.wrappers.as_slice(), right.identities.as_slice()))
        });
        let mut support_indices = BTreeMap::new();
        let mut support_of = |node| {
            let root = self.supports.root(node);
            let next =
                SupportId(u32::try_from(support_indices.len()).expect("HIR support capacity"));
            *support_indices.entry(root).or_insert(next)
        };
        let envelope = std::mem::take(&mut self.envelope)
            .into_iter()
            .map(|(key, node)| (key, support_of(node)))
            .collect();
        let port_supports: Rc<[_]> = self
            .port_nodes
            .iter()
            .copied()
            .map(&mut support_of)
            .collect();
        let mut support_positions = BTreeMap::<_, Vec<_>>::new();
        #[cfg(test)]
        let mut operations = BTreeMap::new();
        for (site, nodes) in self
            .snapshot
            .blocks
            .iter()
            .flat_map(|block| self.sites.range((block.0, 0)..=(block.0, usize::MAX)))
        {
            let mut supports: Vec<_> = nodes.iter().copied().map(&mut support_of).collect();
            supports.sort_unstable();
            supports.dedup();
            for &support in &supports {
                support_positions
                    .entry((support, BlockId(site.0)))
                    .or_default()
                    .push(site.1);
            }
            #[cfg(test)]
            operations.insert(*site, supports.into_boxed_slice());
        }
        #[cfg(test)]
        let conditional_supports = conditional.into_iter().map(&mut support_of).collect();
        let result_supports: BTreeMap<_, _> = std::mem::take(&mut self.result_nodes)
            .into_iter()
            .map(|(slot, node)| (slot, support_of(node)))
            .collect();
        let mut reach_sites: InlineVec<_> = std::mem::take(&mut self.reach_sites)
            .into_iter()
            .map(|((block, position), node)| {
                let orders = &transfer.blocks[&BlockId(block)];
                let order = orders
                    .statements
                    .get(position)
                    .copied()
                    .unwrap_or(orders.terminator);
                (order, node)
            })
            .collect();
        reach_sites.sort_unstable_by_key(|&(order, _)| order);
        let reach_supports: BTreeMap<_, _> = reach_sites
            .into_iter()
            .map(|(order, node)| (order, support_of(node)))
            .collect();
        let mut call_components = BTreeMap::<_, BTreeMap<usize, Vec<SupportId>>>::new();
        for ((block, position), callee, node) in std::mem::take(&mut self.call_components) {
            call_components
                .entry((support_of(node), BlockId(block)))
                .or_default()
                .entry(position)
                .or_default()
                .push(callee);
        }
        for components in call_components.values_mut().flat_map(BTreeMap::values_mut) {
            components.sort_unstable();
            components.dedup();
        }
        let linear = linear_contracts.map(|contracts| {
            let block = self.snapshot.function.entry;
            let orders = &transfer.blocks[&block];
            let mut calls = BTreeMap::<_, Vec<_>>::new();
            for &position in &orders.structural_calls {
                if let Some(&owner) = reach_supports.get(&orders.statements[position]) {
                    calls.entry(owner).or_default().push(position);
                }
            }
            for (&(support, _), positions) in &support_positions {
                let owned = calls.entry(support).or_default();
                for &position in positions {
                    if orders.structural_calls.binary_search(&position).is_ok() {
                        owned.push(position);
                    }
                }
                owned.sort_unstable();
                owned.dedup();
            }
            calls.retain(|_, owned| !owned.is_empty());
            let mut projected_calls = BTreeMap::new();
            for (&site, (_, projected)) in orders.structural_calls.iter().zip(&contracts) {
                if let Some(projected) = projected {
                    projected_calls.insert(site, Rc::clone(&projected.port_supports));
                }
            }
            let pure = calls
                .iter()
                .filter_map(|(&support, owned)| {
                    let [site] = owned.as_slice() else {
                        return None;
                    };
                    let at = orders.structural_calls.binary_search(site).ok()?;
                    let (whole_shared_loads, projected) = &contracts[at];
                    let positions = support_positions
                        .get(&(support, block))
                        .map_or(&[][..], Vec::as_slice);
                    if positions.is_empty() {
                        return whole_shared_loads
                            .iter()
                            .all(|&shared| shared)
                            .then_some(support);
                    }
                    let selected = call_components.get(&(support, block))?.get(site)?;
                    // A sibling mutable/staged operand is not a reason to
                    // enumerate this gate: its routes are assigned at the
                    // operand's acquisition and coupled on caller incidence.
                    (positions == [*site]
                        && projected.is_some_and(|callee| {
                            let plan = callee.linear().expect("projected linear callee");
                            selected.iter().all(|id| plan.pure.contains(id))
                                && callee
                                    .envelope
                                    .iter()
                                    .filter(|(_, owner)| selected.binary_search(owner).is_ok())
                                    .all(|(&(parameter, _, _), _)| whole_shared_loads[parameter])
                        }))
                    .then_some(support)
                })
                .collect();
            LinearReplay {
                calls: calls
                    .into_iter()
                    .map(|(id, calls)| (id, calls.into_boxed_slice()))
                    .collect(),
                projected_calls,
                pure,
            }
        });
        let support_count = support_indices.len();
        let mut ports_by_support = vec![Vec::new(); support_count];
        for (port, (&support, &node)) in port_supports.iter().zip(&self.port_nodes).enumerate() {
            if node < sparse_nodes {
                ports_by_support[support.0 as usize].push(PortId(port as u32));
            }
        }
        // An observed edge needs its holder in the predecessor even when two
        // independent supports only share a read of that holder.
        for (port, &support) in self.ports.iter().zip(port_supports.iter()) {
            if let EntryPort::Edge(holder, _) = *port {
                ports_by_support[support.0 as usize].push(holder);
            }
        }
        let forwarded_support = forwarded.as_ref().map(|_| {
            let writes = ordered_writes.as_ref().expect("projected ordered steps");
            let support = port_supports[writes[0].target.0 as usize];
            debug_assert!(
                writes
                    .iter()
                    .all(|write| port_supports[write.target.0 as usize] == support)
            );
            // The real call replays once over a single predecessor. Seed
            // its untouched operands without coupling their owning supports.
            let ports = &mut ports_by_support[support.0 as usize];
            ports.extend(
                self.ports
                    .iter()
                    .zip(&self.port_nodes)
                    .enumerate()
                    .filter_map(|(index, (port, &node))| {
                        (node < sparse_nodes && matches!(port, EntryPort::Value { .. }))
                            .then_some(PortId(index as u32))
                    }),
            );
            support
        });
        for ports in &mut ports_by_support {
            ports.sort_unstable();
            ports.dedup();
        }
        let total = transfer.recurring.is_empty()
            && self.snapshot.blocks.iter().all(|block| {
                !transfer.successors[block].is_empty()
                    || matches!(
                        self.checker.module.blocks[self.checker.block_index_by_id[block]]
                            .terminator,
                        HirTerminator::Return(_) | HirTerminator::ReturnError(_)
                    )
            })
            && self.snapshot.calls.iter().all(|call| match call.target {
                CallTarget::External(_) => true,
                CallTarget::Local(callee) => {
                    self.callees.get(callee).is_some_and(|callee| callee.total)
                }
                _ => false,
            });
        let structural_call_reach = self.snapshot.calls.iter().all(|call| {
            matches!(call.target, CallTarget::External(_))
                || matches!(call.target, CallTarget::Local(callee)
                    if matches!(call.continuation, CallContinuation::Statement)
                        && self.callees.get(callee).is_some_and(|callee| callee.total))
        });
        let mut demanded = vec![false; support_count];
        if let Some(support) = forwarded_support {
            demanded[support.0 as usize] = true;
        } else if structural_call_reach && linear.is_none() {
            for (demanded, ports) in demanded.iter_mut().zip(&ports_by_support) {
                *demanded = !ports.is_empty();
            }
        } else {
            for &support in support_positions
                .keys()
                .map(|(support, _)| support)
                .chain(reach_supports.values())
            {
                demanded[support.0 as usize] = true;
            }
        }
        for &support in result_supports.values() {
            demanded[support.0 as usize] = true;
        }
        let mut replay_supports: Vec<_> = demanded
            .into_iter()
            .enumerate()
            .filter_map(|(id, needed)| needed.then_some(SupportId(id as u32)))
            .collect();
        if replay_supports.is_empty() {
            // Routing coordinates alone have no independent continuation; probe reach once.
            replay_supports.push(SupportId(support_count as u32));
        }
        let mut observations = BTreeMap::<_, EntryObservations>::new();
        for (port, parameter) in tested_wrappers {
            observations
                .entry(port_supports[port.0 as usize])
                .or_default()
                .wrappers
                .push((port, parameter));
        }
        for predicate in guards {
            let Predicate::Equal(IdentityKind::Allocation, left, right) = predicate else {
                unreachable!("structural guards observe allocation equality");
            };
            let support = port_supports[left.0 as usize];
            debug_assert_eq!(support, port_supports[right.0 as usize]);
            observations
                .entry(support)
                .or_default()
                .identities
                .push(predicate);
        }
        let ordered = ordered_writes.and_then(|writes| {
            let mut selected: BTreeSet<_> = ordered_holders
                .into_iter()
                .map(|port| port_supports[port.0 as usize])
                .collect();
            if let Some(support) = forwarded_support {
                selected.insert(support);
            }
            if selected.is_empty() {
                return None;
            }
            let mut by_support = BTreeMap::<_, OrderedWrites>::new();
            let mut snapshot_cells = Vec::new();
            for write in writes {
                let port = write.target;
                let support = port_supports[port.0 as usize];
                if selected.contains(&support) {
                    by_support
                        .entry(support)
                        .or_insert_with(|| OrderedWrites::Scalar(Vec::new()))
                        .push(write);
                } else {
                    debug_assert!(write.fresh.is_none(), "a fresh edit has an ordered owner");
                    snapshot_cells.push((support, port));
                }
            }
            snapshot_cells.sort_unstable();
            snapshot_cells.dedup();
            #[cfg(feature = "benchmark_counters")]
            add_frontend_counter(
                FrontendCounter::BorrowOrderedAcceptedSupports,
                by_support.len(),
            );
            let streams = by_support
                .into_iter()
                .map(|(support, writes)| writes.freeze(support))
                .collect();
            let helpers = if forwarded.is_some() {
                Box::<[Arc<()>]>::default()
            } else {
                self.snapshot
                    .calls
                    .iter()
                    .map(|call| {
                        let CallTarget::Generated(identity) = call.target else {
                            unreachable!("ordered eligibility proves every helper")
                        };
                        Arc::clone(&self.checker.module.ordered_void_helpers[identity.as_ref()])
                    })
                    .collect()
            };
            Some(Arc::new(OrderedDescriptor {
                provider: self.ordered_provider(),
                ports: self.ports.clone().into_boxed_slice(),
                support_count,
                streams,
                snapshot_cells: snapshot_cells.into_boxed_slice(),
                result_supports: result_supports.values().copied().collect(),
                helpers,
            }))
        });
        let call_routes = self
            .snapshot
            .calls
            .iter()
            .map(|call| {
                let block = &transfer.blocks[&BlockId(call.site.0)];
                CallRoute {
                    order: block
                        .statements
                        .get(call.site.1)
                        .copied()
                        .unwrap_or(block.terminator),
                    target: call.target.clone(),
                    args: call.args.into(),
                    continuation: call.continuation,
                }
            })
            .collect();
        #[cfg(feature = "benchmark_counters")]
        self.counts.record(self.ports.len());
        SparseFunction {
            congruence,
            ports: self.ports,
            port_supports,
            support_count,
            result_supports,
            ports_by_support,
            replay_supports: replay_supports.into_boxed_slice(),
            observations,
            validation: validation.into_boxed_slice(),
            validation_parameters: validation_parameters.into_boxed_slice(),
            #[cfg(test)]
            operations,
            operations_by_support: support_positions
                .into_iter()
                .map(|(key, positions)| (key, positions.into_boxed_slice()))
                .collect(),
            call_components,
            reach_supports,
            replay: match (ordered, linear) {
                (Some(descriptor), linear) => SparseReplayPlan::Ordered(Rc::new(OrderedReplay {
                    linear,
                    descriptor,
                    forwarded: forwarded
                        .map(|forwarded| ForwardedOrdered(Arc::clone(forwarded.descriptor))),
                })),
                (None, Some(linear)) => SparseReplayPlan::Linear(linear),
                (None, None) => SparseReplayPlan::Ordinary,
            },
            #[cfg(test)]
            conditional_supports,
            #[cfg(test)]
            counts: self.counts,
            transfer,
            envelope,
            boundary_sources,
            call_routes,
            structural_call_reach,
            total,
            dependencies_acyclic,
        }
    }

    fn projected_local_call(&self, position: usize) -> Option<&'a SparseFunction> {
        let call = &self.snapshot.calls[position];
        let CallTarget::Local(target) = call.target else {
            return None;
        };
        let callee = self.callees.get(target)?;
        if !self.linear || callee.linear().is_none() {
            return None;
        }
        let staged = self
            .call_operand_schedule(call)
            .is_some_and(|site| site.stages().next().is_some());
        let mutable =
            (0..call.args.len()).any(|index| self.call_contracts[position].is_mutable(index));
        // A prefix without any certified operand route cannot be assigned
        // to an independently projected mutable component.
        (!staged && !mutable
            || (0..call.args.len()).all(|parameter| {
                callee
                    .envelope
                    .range((parameter, Box::default(), DemandKind::Value)..)
                    .next()
                    .is_some_and(|(&(index, _, _), _)| index == parameter)
            }))
        .then_some(callee)
    }

    fn call_operand_schedule(&self, call: &IndexedCall<'_>) -> Option<&'a CallOperandSite> {
        self.operand_site(call.site)
    }

    fn operand_site(&self, site: IndexedSite) -> Option<&'a CallOperandSite> {
        let block_id = BlockId(site.0);
        let block = &self.checker.module.blocks[self.checker.block_index_by_id[&block_id]];
        let schedule = self.checker.module.side_table.call_operands();
        let dispatch = block
            .statements
            .get(site.1)
            .map_or(CallOperandDispatch::Terminator(block_id), |statement| {
                CallOperandDispatch::Statement(statement.id)
            });
        schedule
            .at_dispatch(dispatch)
            .and_then(|site| schedule.site(site))
    }

    fn connect_linear_operands(&mut self) {
        let block_id = self.snapshot.function.entry;
        let block = &self.checker.module.blocks[self.checker.block_index_by_id[&block_id]];
        let schedule = self.checker.module.side_table.call_operands();
        let stage_positions: FxHashMap<_, _> = block
            .statements
            .iter()
            .enumerate()
            .filter_map(|(position, statement)| {
                schedule
                    .at_stage(statement.id)
                    .map(|_| (statement.id, position))
            })
            .collect();
        for (position, call) in self.snapshot.calls.iter().enumerate() {
            if let Some(callee) = self.projected_local_call(position) {
                let nodes: BTreeMap<_, _> = self
                    .call_components
                    .iter()
                    .filter(|&&(site, _, _)| site == call.site)
                    .map(|&(_, support, node)| (support, node))
                    .collect();
                if !nodes.is_empty() {
                    // Passing the same actual to two callee components must
                    // keep those selections joint in the caller.
                    for (&(parameter, _, _), support) in &callee.envelope {
                        if let Some(&node) = nodes.get(support) {
                            self.demand_value(
                                call.args[parameter],
                                &[],
                                DemandKind::Route,
                                node,
                                call.site,
                            );
                        }
                    }
                    for stage in self
                        .call_operand_schedule(call)
                        .into_iter()
                        .flat_map(CallOperandSite::stages)
                    {
                        let parameter = stage.key.abi_slot as usize;
                        let site = (call.site.0, stage_positions[&stage.statement]);
                        let mut owners = InlineVec::Empty;
                        for (&(index, _, _), support) in &callee.envelope {
                            if index == parameter
                                && let Some(&node) = nodes.get(support)
                                && !owners.contains(&node)
                            {
                                owners.push(node);
                            }
                        }
                        for node in owners {
                            self.connect_linear_stage(stage, site, node);
                        }
                    }
                    continue;
                }
            }
            let node = *self
                .reach_sites
                .entry(call.site)
                .or_insert_with(|| self.supports.insert());
            if let Some(effects) = self.sites.get(&call.site) {
                for &other in effects {
                    self.supports.couple(node, other);
                }
            }
            // A call can retain storage or a loan through an operand even
            // when that route has no candidate equality predicate.
            for &actual in call.args {
                self.demand_value(actual, &[], DemandKind::Route, node, call.site);
            }
            for stage in self
                .call_operand_schedule(call)
                .into_iter()
                .flat_map(CallOperandSite::stages)
            {
                self.connect_linear_stage(
                    stage,
                    (call.site.0, stage_positions[&stage.statement]),
                    node,
                );
            }
        }
    }

    fn connect_linear_stage(&mut self, stage: &CallOperandStage, site: (u32, usize), node: usize) {
        let roots = self.sites.entry(site).or_default();
        for &other in roots.iter() {
            self.supports.couple(node, other);
        }
        roots.push(node);
        let demand = match stage.kind {
            // A whole reservation neither writes nor retargets its wrapper.
            // Its presentation is the ABI actual: the caller already connects
            // that route, and collect_call_roots demands any dispatch write.
            CallOperandStageKind::Whole => return,
            CallOperandStageKind::ProjectedPin => DemandKind::Cell,
            _ => DemandKind::Value,
        };
        self.demand_value(stage.presentation, &[], demand, node, site);
    }

    fn connect_control(&mut self, #[cfg(test)] conditional: &mut Vec<usize>) {
        let cfg = SparseCfg::new(
            self.checker,
            self.snapshot,
            |target| match target {
                CallTarget::External(_) => true,
                CallTarget::Local(callee) => {
                    self.callees.get(callee).is_some_and(|callee| callee.total)
                }
                _ => false,
            },
            true,
            #[cfg(any(test, feature = "benchmark_counters"))]
            |count| self.counts.reverse_visits += count,
        );
        if cfg.may_recur(
            #[cfg(any(test, feature = "benchmark_counters"))]
            |count| self.counts.reverse_visits += count,
        ) {
            // Iterations can share a trip count or skip a reconvergence.
            // Couple their state until there is a local recurrence proof.
            let mut sites = self
                .sites
                .values()
                .flatten()
                .chain(self.reach_sites.values())
                .copied();
            if let Some(first) = sites.next() {
                for site in sites {
                    count_index_work!(self.counts.support_candidates += 1);
                    self.supports.couple(first, site);
                }
                #[cfg(test)]
                conditional.push(first);
            }
            return;
        }
        let joins = cfg.postdominators(
            #[cfg(any(test, feature = "benchmark_counters"))]
            |count| self.counts.reverse_visits += count,
        );
        let mut reuse = FxHashMap::default();
        let mut seen = vec![0; cfg.successors.len()];
        let mut joined_to_exit = None;
        let mut work = Vec::new();
        let mut affected = Vec::new();
        for (branch, successors) in cfg.successors.iter().enumerate() {
            if successors.len() < 2 && !cfg.unproved_continuation[branch] {
                continue;
            }
            let join = joins[branch];
            let block = self.snapshot.blocks[branch];
            let branch_block = &self.checker.module.blocks[self.checker.block_index_by_id[&block]];
            let term = &branch_block.terminator;
            affected.clear();
            let stamp = branch + 1;
            if join == cfg.exit {
                // No reconvergence is proved for the continuing alternatives.
                if let Some(first) = joined_to_exit {
                    affected.push(first);
                } else {
                    affected.extend(self.sites.values().flatten().copied());
                    affected.extend(self.reach_sites.values().copied());
                    joined_to_exit = affected.first().copied();
                }
            } else {
                if let Some(nodes) = self.sites.get(&(block.0, branch_block.statements.len())) {
                    affected.extend(nodes);
                }
                affected.extend(
                    self.reach_sites
                        .range((block.0, 0)..=(block.0, usize::MAX))
                        .map(|(_, &node)| node),
                );
                work.extend_from_slice(successors);
                while let Some(next) = work.pop() {
                    count_index_work!(self.counts.reverse_visits += 1);
                    if next == join
                        || next == cfg.exit
                        || std::mem::replace(&mut seen[next], stamp) == stamp
                    {
                        continue;
                    }
                    let block = self.snapshot.blocks[next];
                    affected.extend(
                        self.sites
                            .range((block.0, 0)..=(block.0, usize::MAX))
                            .flat_map(|(_, nodes)| nodes.iter().copied()),
                    );
                    affected.extend(
                        self.reach_sites
                            .range((block.0, 0)..=(block.0, usize::MAX))
                            .map(|(_, &node)| node),
                    );
                    work.extend_from_slice(&cfg.successors[next]);
                }
            }
            let Some(&first) = affected.first() else {
                continue;
            };
            #[cfg(test)]
            conditional.push(first);
            for &node in &affected[1..] {
                self.couple(first, node);
            }
            let site = (block.0, branch_block.statements.len());
            if let HirTerminator::If { condition, .. } = term {
                self.demand_value(*condition, &[], DemandKind::Value, first, site);
                let expression = self.checker.module.expressions.expression(*condition);
                if let HirExpressionKind::Load(place) = expression.kind {
                    let key = self.place_path(place, &[]);
                    if let Some(previous) = reuse.insert(key, first) {
                        self.couple(previous, first);
                    }
                }
            } else {
                let mut operands = Vec::new();
                collect_terminator_loaded_locals(
                    &self.checker.module.expressions,
                    term,
                    &mut |local| operands.push(local),
                );
                for local in operands {
                    self.demand_place(
                        IndexedPlace {
                            local,
                            path: Box::default(),
                        },
                        DemandKind::Value,
                        first,
                        site,
                    );
                }
            }
        }
    }
}

fn outcome_slot(slot: Option<usize>) -> (bool, usize) {
    (slot.is_none(), slot.unwrap_or(0))
}

fn join_selectors(prefix: &[CallField], tail: &[CallField]) -> Box<[CallField]> {
    [prefix, tail].concat().into_boxed_slice()
}

fn payload(variant: usize, field: usize) -> CallField {
    CallField::Payload {
        variant: variant as u32,
        field: field as u32,
    }
}
