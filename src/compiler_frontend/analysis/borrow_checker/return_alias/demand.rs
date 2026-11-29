//! Structural source routes, reverse demands and support coupling.

#[cfg(test)]
#[path = "tests/demand.rs"]
mod tests;

use super::super::metadata::collect_terminator_loaded_locals;
#[cfg(any(test, feature = "benchmark_counters"))]
use super::index::IndexCounts;
use super::index::{
    CallContinuation, CallRoute, EntryObservations, IndexedCall, IndexedSite, Input, LinearReplay,
    Snapshot, SparseCfg, SparseFunction, SparseTransferIndex,
};
use super::is_heap;
use crate::compiler_frontend::analysis::borrow_checker::transfer::InlineVec;
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::collection::{
    call_member_result, call_member_writes,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::call_semantics::{
    BorrowedCall, CallReturns,
};
use crate::compiler_frontend::analysis::borrow_checker::{BorrowCheckError, BorrowChecker};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalReturnAlias};
use crate::compiler_frontend::hir::expression_store::{HirExpressionStore, HirProjection};
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, HirMapOp, ValueKind};
use crate::compiler_frontend::hir::hir_datatypes::classify_hir_type;
use crate::compiler_frontend::hir::hir_side_table::{
    CallOperandDispatch, CallOperandSite, CallOperandStage, CallOperandStageKind,
};
use crate::compiler_frontend::hir::ids::{BlockId, FieldId, FunctionId, HirValueId, LocalId};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::HirWriteTarget;
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::public_call_summary::typed::{
    EntryPort, PortId, ReachKind, SupportId,
    guard::{IdentityKind, Predicate},
};
use crate::compiler_frontend::public_call_summary::{CallField, PublicCallParameterAccess};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Bound::{Included, Unbounded};
use std::rc::Rc;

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
pub(super) enum DemandKind {
    Value,
    Route,
    Guard(usize),
    Cell,
    Retarget,
    Reach(ReachKind),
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
            Self::CallResult(..) => None,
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
            Some(Input::Member(_) | Input::Jump(_)) | None => false,
        }
}

#[derive(Default)]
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
    #[cfg(any(test, feature = "benchmark_counters"))]
    counts: IndexCounts,
    supports: Supports,
    sites: BTreeMap<IndexedSite, Vec<usize>>,
    call_components: Vec<(IndexedSite, SupportId, usize)>,
    reach_sites: BTreeMap<IndexedSite, usize>,
    pub(super) linear: bool,
    pub(super) has_call_guards: bool,
    stores: FxHashMap<LocalId, Vec<(IndexedPlace, IndexedSite, StoreSource)>>,
    result_nodes: BTreeMap<(bool, usize), usize>,
    local_nodes: FxHashMap<(IndexedPlace, DemandKind), usize>,
    ports: Vec<EntryPort>,
    port_index: FxHashMap<EntryPort, PortId>,
    port_nodes: Vec<usize>,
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
    work: VecDeque<(IndexedPlace, DemandKind, usize)>,
    value_work: VecDeque<(HirValueId, Box<[CallField]>, DemandKind, usize)>,
    value_nodes: FxHashMap<(HirValueId, Box<[CallField]>, DemandKind), usize>,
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
    ) -> Self {
        Self {
            checker,
            callees,
            call_contracts: Vec::with_capacity(snapshot.calls.len()),
            declaration_routes,
            call_sources: FxHashMap::default(),
            call_inputs: FxHashMap::default(),
            guard_candidates: Vec::new(),
            guard_groups: 0,
            projected_guard_pairs: Vec::new(),
            snapshot,
            field_ordinals,
            parameter_indices,
            #[cfg(any(test, feature = "benchmark_counters"))]
            counts: IndexCounts {
                #[cfg(test)]
                index_builds: 1,
                ..IndexCounts::default()
            },
            supports: Supports::default(),
            sites: BTreeMap::new(),
            call_components: Vec::new(),
            reach_sites: BTreeMap::new(),
            linear: false,
            has_call_guards: false,
            stores: FxHashMap::default(),
            result_nodes: BTreeMap::new(),
            local_nodes: FxHashMap::default(),
            ports: Vec::new(),
            port_index: FxHashMap::default(),
            port_nodes: Vec::new(),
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
                HirProjection::Index(_) => CallField::Elem,
            })
            .chain(tail.iter().copied())
            .collect();
        IndexedPlace {
            local: place.root,
            path,
        }
    }

    fn demand_place(&mut self, mut place: IndexedPlace, mut kind: DemandKind, node: usize) {
        count_index_work!(self.counts.access_incidences += 1);
        let prefix = self.finite_prefix(self.checker.local_types[&place.local], &place.path);
        if prefix != place.path.len() {
            // A recursive layout tail is a typed reach family, not a
            // new coordinate each time this path crosses a call or loop.
            place.path = place.path[..prefix].into();
            kind = DemandKind::Reach(if kind.writes() {
                ReachKind::EntryStructure
            } else {
                ReachKind::Referent
            });
        }
        match self.local_nodes.entry((place, kind)) {
            Entry::Occupied(entry) => {
                let first = *entry.get();
                self.couple(first, node);
            }
            Entry::Vacant(entry) => {
                self.work.push_back((entry.key().0.clone(), kind, node));
                entry.insert(node);
            }
        }
    }

    fn demand_value(
        &mut self,
        value: HirValueId,
        path: &[CallField],
        kind: DemandKind,
        node: usize,
    ) {
        self.demand_value_path(value, path.into(), kind, node);
    }

    fn demand_value_path(
        &mut self,
        value: HirValueId,
        path: Box<[CallField]>,
        kind: DemandKind,
        node: usize,
    ) {
        match self.value_nodes.entry((value, path, kind)) {
            Entry::Occupied(entry) => {
                let first = *entry.get();
                self.couple(first, node);
            }
            Entry::Vacant(entry) => {
                self.value_work
                    .push_back((value, entry.key().1.clone(), kind, node));
                entry.insert(node);
            }
        }
    }

    fn entry(&mut self, param: usize, place: &IndexedPlace, kind: DemandKind, node: usize) {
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

    fn visit_place(&mut self, place: IndexedPlace, kind: DemandKind, node: usize) {
        if let Some(&param) = self.parameter_indices.get(&place.local) {
            self.entry(param, &place, kind, node);
        }
        self.demand_stored_sources(&place, kind, node);
        let definitions = self.snapshot.definitions.get(&place.local);
        if let Some(definitions) = definitions {
            for &(site, _) in definitions {
                count_index_work!(self.counts.reverse_visits += 1);
                self.sites.entry(site).or_default().push(node);
            }
        }
        if kind.writes() {
            if let Some(sources) = self.snapshot.aliases.get(&place.local) {
                for &source in sources {
                    let next = self.place_path(source, &place.path);
                    let kind = if next.path.is_empty() {
                        kind
                    } else if kind == DemandKind::Retarget {
                        DemandKind::Cell
                    } else {
                        kind
                    };
                    self.demand_place(next, kind, node);
                }
            }
            if place.path.is_empty() && !matches!(kind, DemandKind::Reach(_)) {
                return;
            }
        }
        if let Some(definitions) = definitions {
            for &(_, source) in definitions {
                count_index_work!(self.counts.reverse_visits += 1);
                if let Some(predecessor) = source.predecessor(&place.path) {
                    self.demand_predecessor(predecessor, kind, node);
                    if let Input::Member(receiver) = source {
                        self.demand_value(
                            receiver,
                            &[],
                            DemandKind::Reach(ReachKind::Referent),
                            node,
                        );
                    }
                } else if let Input::CallResult(call, slot) = source {
                    self.demand_call_result(call, slot, &place, kind, node);
                }
            }
        }
    }

    fn demand_predecessor(&mut self, predecessor: ResultDemand, kind: DemandKind, node: usize) {
        match predecessor {
            ResultDemand::Value(value, path) => self.demand_value_path(value, path, kind, node),
            ResultDemand::Place(place) => self.demand_place(place, kind, node),
        }
    }

    fn value_predecessor(&self, value: HirValueId, tail: &[CallField]) -> ValuePredecessor {
        match self.checker.module.expressions.expression(value).kind {
            HirExpressionKind::Load(place) => ValuePredecessor::Load(self.place_path(place, tail)),
            HirExpressionKind::Copy(place) => ValuePredecessor::Copy(place),
            HirExpressionKind::VariantPayloadGet {
                source,
                variant_index,
                field_index,
                ..
            } => ValuePredecessor::Selected(
                source,
                join_selectors(&[payload(variant_index, field_index)], tail),
            ),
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
                self.call_components.push((call.site, selected, node));
            }
        } else {
            if let Some(effects) = self.sites.get(&call.site) {
                for &effect in effects {
                    count_index_work!(self.counts.support_candidates += 1);
                    self.supports.couple(node, effect);
                }
            }
            if let CallTarget::Local(target) = call.target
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
            self.demand_member(call.args[receiver], &place.path, kind, node);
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
                        self.demand_opaque_result(call.args[index], place, kind, reach, node);
                    }
                }
            }
            CallReturns::Summary(_) => {
                if matches!(call.target, CallTarget::Local(_)) {
                    if projected.is_none() && reach != ReachKind::Cell {
                        for &actual in call.args {
                            self.demand_value(actual, &[], DemandKind::Reach(reach), node);
                        }
                    }
                } else {
                    for &actual in call.args {
                        self.demand_opaque_result(actual, place, kind, reach, node);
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
    ) {
        self.demand_value(actual, &[], DemandKind::Reach(reach), node);
        // An opaque whole-argument alias provides no construction route.
        // Its selectors can only be refined when the result has the same type.
        if !result.path.is_empty()
            && self.checker.module.expressions.expression(actual).ty
                == self.checker.local_types[&result.local]
        {
            self.demand_value(actual, &result.path, kind, node);
        }
    }

    fn demand_member(
        &mut self,
        receiver: HirValueId,
        tail: &[CallField],
        kind: DemandKind,
        node: usize,
    ) {
        let path = join_selectors(&[CallField::Elem], tail);
        self.demand_value_path(receiver, path, kind, node);
        self.demand_value(receiver, &[], DemandKind::Reach(ReachKind::Referent), node);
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
    ) {
        let expressions = &self.checker.module.expressions;
        match self.value_predecessor(value, tail) {
            ValuePredecessor::Load(place) => self.demand_place(place, kind, node),
            ValuePredecessor::Copy(place) => {
                let source = self.place_path(place, tail);
                self.demand_place(source, DemandKind::Value, node);
            }
            ValuePredecessor::Selected(value, path) => {
                self.demand_value_path(value, path, kind, node);
            }
            ValuePredecessor::Construction => {
                if kind.writes() && !matches!(kind, DemandKind::Reach(_)) && tail.len() == 1 {
                    // Replacing a fresh aggregate's own cell cannot write
                    // through the object previously stored in that cell.
                    return;
                }
                if let Some((&selector, tail)) = tail.split_first()
                    && self.visit_constructed_children(
                        value,
                        Some(selector),
                        |builder, _, child| {
                            builder.demand_value(child, tail, kind, node);
                        },
                    )
                {
                    return;
                }
                for child in expressions.child_values(value) {
                    self.demand_value(child, &[], DemandKind::Value, node);
                }
            }
            ValuePredecessor::None => {}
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
                    fields,
                    variant_index,
                    ..
                },
                selected,
            ) => {
                let fields = expressions.variant_fields(*fields);
                if let Some(selector @ CallField::Payload { variant, field }) = selected {
                    if variant as usize == *variant_index
                        && let Some(field) = fields.get(field as usize)
                    {
                        visit(self, selector, field.value);
                    }
                } else if selected.is_none() {
                    for (field, child) in fields.iter().enumerate() {
                        visit(self, payload(*variant_index, field), child.value);
                    }
                } else {
                    return false;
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
            while let Some((place, kind, node)) = self.work.pop_front() {
                count_index_work!(self.counts.reverse_visits += 1);
                self.visit_place(place, kind, node);
            }
            let Some((value, path, kind, node)) = self.value_work.pop_front() else {
                break;
            };
            count_index_work!(self.counts.reverse_visits += 1);
            self.visit_value(value, &path, kind, node);
        }
    }

    pub(super) fn collect_roots(&mut self) {
        let expressions = &self.checker.module.expressions;
        for &(site, place, source) in &self.snapshot.writes {
            let node = self.site(site);
            let retargets = whole_write_can_retarget(place, source, expressions);
            let kind = if retargets {
                DemandKind::Retarget
            } else {
                DemandKind::Cell
            };
            self.observe(Observation::Place(place, kind), node);
            let cell_reach = DemandKind::Reach(ReachKind::Cell);
            match source {
                Some(Input::Value(value)) => {
                    self.observe(Observation::Value(value), node);
                    if retargets {
                        self.demand_value(value, &[], cell_reach, node);
                    }
                }
                Some(Input::CallResult(call, slot)) => self.demand_call_result(
                    call,
                    slot,
                    &self.place_path(place, &[]),
                    cell_reach,
                    node,
                ),
                Some(Input::Member(_) | Input::Jump(_)) | None => {}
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
                self.demand_value(receiver, &[], DemandKind::Reach(kind), node);
                if op.requires_mutable_receiver() {
                    self.demand_value(receiver, &[CallField::Elem], DemandKind::Cell, node);
                    self.demand_value(receiver, &[CallField::MapKey], DemandKind::Cell, node);
                }
                if op == HirMapOp::Set {
                    for &argument in args {
                        self.observe(Observation::Value(argument), node);
                    }
                }
            }
        }

        for &(site, error, slot, value) in &self.snapshot.returns {
            let node = self.site(site);
            if let Some(&previous) = self.result_nodes.get(&(error, slot)) {
                self.couple(previous, node);
            } else {
                self.result_nodes.insert((error, slot), node);
            }
            self.observe(Observation::Value(value), node);
        }
    }

    fn index_store(
        &mut self,
        place: IndexedPlace,
        site: IndexedSite,
        sources: impl Iterator<Item = StoreSource>,
    ) {
        let destinations = self.store_destinations(place);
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

    fn store_destinations(&mut self, place: IndexedPlace) -> InlineVec<IndexedPlace> {
        let forwards_place = if place.path.is_empty() {
            self.snapshot.aliases.contains_key(&place.local)
        } else {
            self.snapshot.definitions.contains_key(&place.local)
        };
        if !forwards_place {
            return InlineVec::One(place);
        }
        let mut destinations = InlineVec::Empty;
        let mut pending = InlineVec::One(place);
        let mut seen = FxHashSet::default();
        while let Some(place) = pending.pop() {
            let prefix = self.finite_prefix(self.checker.local_types[&place.local], &place.path);
            if prefix != place.path.len() || !seen.insert(place.clone()) {
                continue;
            }
            if place.path.is_empty() {
                for &alias in self
                    .snapshot
                    .aliases
                    .get(&place.local)
                    .into_iter()
                    .flatten()
                {
                    pending.push(self.place_path(alias, &[]));
                }
            } else {
                for &(_, definition) in self
                    .snapshot
                    .definitions
                    .get(&place.local)
                    .into_iter()
                    .flatten()
                {
                    match definition.predecessor(&place.path) {
                        Some(ResultDemand::Value(value, path)) => {
                            self.visit_store_places(value, path, &mut pending)
                        }
                        Some(ResultDemand::Place(place)) => pending.push(place),
                        None => {
                            let Input::CallResult(position, slot) = definition else {
                                unreachable!("only call results need result routing");
                            };
                            self.visit_result_routes(
                                position,
                                slot,
                                &place,
                                |builder, actual, source, output, tail| {
                                    // A result slot is not its source wrapper. A
                                    // store beneath a forwarded allocation is.
                                    if output.is_empty() && !tail.is_empty() {
                                        builder.visit_store_places(
                                            actual,
                                            join_selectors(&source.input, tail),
                                            &mut pending,
                                        );
                                    }
                                },
                            );
                        }
                    }
                }
            }
            destinations.push(place);
        }
        destinations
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
        destinations: &mut InlineVec<IndexedPlace>,
    ) {
        let mut pending = InlineVec::One((value, path));
        while let Some((value, path)) = pending.pop() {
            match self.value_predecessor(value, &path) {
                ValuePredecessor::Load(place) => destinations.push(place),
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
                    || self.snapshot.aliases.contains_key(&place.root))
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
                    self.visit_store_places(actual, output.clone(), &mut destinations);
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

    fn demand_stored_sources(&mut self, place: &IndexedPlace, kind: DemandKind, node: usize) {
        if kind.writes() && place.path.is_empty() {
            return;
        }
        self.visit_stored_sources(place, |builder, site, input, _| {
            builder.sites.entry(site).or_default().push(node);
            builder.demand_predecessor(input, kind, node);
        });
    }

    fn guard_group(&mut self) -> usize {
        let group = self.guard_groups;
        self.guard_groups += 1;
        group
    }

    pub(super) fn collect_call_roots(&mut self) -> Result<(), BorrowCheckError> {
        let checker = self.checker;
        let expressions = &checker.module.expressions;
        let signatures = checker.call_signatures();
        for call in &self.snapshot.calls {
            self.call_contracts.push(signatures.resolve(
                call.target,
                call.args.len(),
                &checker.diagnostics,
            )?);
        }
        for (position, call) in self.snapshot.calls.iter().enumerate() {
            if let CallTarget::Local(target) = call.target {
                if let Some(callee) = self.callees.get(target) {
                    // Project an entire callee component into an actual support.
                    // Independently certified callee effects are not all joined
                    // just because they occur at one call site.
                    let mut nodes = FxHashMap::default();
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
                        self.demand_value(actual, path, *kind, node);
                    }
                    for (&support, observations) in &callee.observations {
                        let Some(&node) = nodes.get(&support) else {
                            continue;
                        };
                        for &predicate in &observations.identities {
                            let Predicate::Equal(IdentityKind::Allocation, left, right) = predicate
                            else {
                                unreachable!("structural guards observe allocation equality");
                            };
                            let pair = (self.guard_group(), self.guard_group());
                            self.projected_guard_pairs.push(pair);
                            self.has_call_guards = true;
                            for (port, group) in [(left, pair.0), (right, pair.1)] {
                                let EntryPort::Value { parameter, path } =
                                    &callee.ports[port.0 as usize]
                                else {
                                    unreachable!("allocation predicate requires a value port");
                                };
                                self.demand_value(
                                    call.args[*parameter],
                                    path,
                                    DemandKind::Guard(group),
                                    node,
                                );
                            }
                        }
                    }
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
                        self.demand_value(actual, &[], DemandKind::Retarget, node);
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
                            self.demand_value(actual, path, kind, node);
                            if writable && !path.is_empty() {
                                self.demand_value(actual, path, DemandKind::Cell, node);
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
                        self.demand_value(receiver, &[field], DemandKind::Cell, node);
                    }
                }
                for (index, &actual) in call.args.iter().enumerate() {
                    if is_mutable(index) {
                        if member_writes.is_empty() {
                            self.demand_value(actual, &[], DemandKind::Retarget, node);
                        }
                        if is_heap(self.checker, expressions.expression(actual).ty)? {
                            self.demand_value(
                                actual,
                                &[],
                                DemandKind::Reach(ReachKind::EntryStructure),
                                node,
                            );
                        }
                    }
                    self.demand_value(actual, &[], DemandKind::Value, node);
                }
            }
        }
        Ok(())
    }

    fn observe(&mut self, observation: Observation, node: usize) {
        match observation {
            Observation::Place(place, kind) => {
                let place = self.place_path(place, &[]);
                self.demand_place(place, kind, node);
            }
            Observation::Value(value) => self.demand_value(value, &[], DemandKind::Value, node),
        }
    }

    // These incidences conservatively couple supports. Admitting a resolved
    // presentation uses the transfer's typed footprint overlap, not these buckets.
    fn connect_compatibility(&mut self) -> Vec<Predicate> {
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
        guards.into_iter().collect()
    }

    fn connect_local_accesses(&mut self) {
        // A local can carry a fresh component that has no entry port. A
        // whole-value observation must still be coupled to writes beneath it.
        for ((place, demand), &node) in &self.local_nodes {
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
                    if let Some(&dependent) = self.local_nodes.get(&key) {
                        count_index_work!(self.counts.support_candidates += 1);
                        self.supports.couple(node, dependent);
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
            .map(|&(_, error, slot, returned)| {
                (
                    StructuralOutput::Result((error, slot)),
                    expressions.expression(returned).ty,
                    ResultDemand::Value(returned, Box::default()),
                    Box::default(),
                )
            })
            .collect();
        for (parameter, &local) in self.snapshot.function.params.iter().enumerate() {
            let place = IndexedPlace {
                local,
                path: Box::default(),
            };
            let ty = self.checker.local_types[&local];
            self.visit_stored_sources(&place, |_, _, demand, path| {
                seeds.push((StructuralOutput::Store(parameter), ty, demand, path.into()));
            });
        }
        for (boundary, result_type, input, path) in seeds {
            work.push((input, path));
            while let Some((demand, output)) = work.pop() {
                count_index_work!(self.counts.reverse_visits += 1);
                let (input_type, input) = match &demand {
                    ResultDemand::Value(value, input) => (expressions.expression(*value).ty, input),
                    ResultDemand::Place(place) => {
                        (self.checker.local_types[&place.local], &place.path)
                    }
                };
                if self.finite_prefix(input_type, input) != input.len()
                    || self.finite_prefix(result_type, &output) != output.len()
                    || !visited.insert((boundary, demand.clone(), output.clone()))
                {
                    continue;
                }
                match demand {
                    ResultDemand::Place(place) => {
                        if let Some(&parameter) = self.parameter_indices.get(&place.local) {
                            sources
                                .entry(boundary)
                                .or_default()
                                .0
                                .entry(output.clone())
                                .or_default()
                                .insert(ResultSource {
                                    parameter,
                                    input: place.path.clone(),
                                });
                        }
                        self.visit_stored_sources(&place, |_, _, demand, tail| {
                            work.push((demand, join_selectors(&output, tail)));
                        });
                        for &(_, input) in self
                            .snapshot
                            .definitions
                            .get(&place.local)
                            .into_iter()
                            .flatten()
                        {
                            count_index_work!(self.counts.reverse_visits += 1);
                            if let Some(actual) = input.predecessor(&place.path) {
                                work.push((actual, output.clone()));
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
                                            ));
                                        },
                                    );
                                }
                            }
                        }
                    }
                    ResultDemand::Value(value, input) => {
                        match self.value_predecessor(value, &input) {
                            ValuePredecessor::Load(place) => {
                                work.push((ResultDemand::Place(place), output))
                            }
                            ValuePredecessor::Selected(source, input) => {
                                work.push((ResultDemand::Value(source, input), output));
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
                                        work.push((ResultDemand::Value(child, input), output));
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

    fn canonicalize_ports(&mut self, guards: &mut [Predicate]) {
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
        for guard in guards.iter_mut() {
            let Predicate::Equal(kind, left, right) = *guard else {
                unreachable!("structural guards observe allocation equality");
            };
            let (left, right) = (map(left), map(right));
            *guard = Predicate::Equal(kind, left.min(right), left.max(right));
        }
        guards.sort_unstable();
    }

    pub(super) fn seal(
        mut self,
        transfer: Rc<SparseTransferIndex>,
        dependencies_acyclic: bool,
    ) -> SparseFunction {
        let boundary_sources = self.collect_result_sources();
        self.drain_demands();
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
        let mut guards = self.connect_compatibility();
        self.canonicalize_ports(&mut guards);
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
                EntryPort::Wrapper(parameter) => Some((PortId(port as u32), parameter)),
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
        let mut support_indices = BTreeMap::new();
        let mut support_of = |node| {
            let root = self.supports.root(node);
            let next =
                SupportId(u32::try_from(support_indices.len()).expect("HIR support capacity"));
            *support_indices.entry(root).or_insert(next)
        };
        let envelope = self
            .envelope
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
        let result_supports: BTreeMap<_, _> = self
            .result_nodes
            .into_iter()
            .map(|(slot, node)| (slot, support_of(node)))
            .collect();
        let mut reach_sites: InlineVec<_> = self
            .reach_sites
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
        for ((block, position), callee, node) in self.call_components {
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
                            let plan = callee.linear.as_ref().expect("projected linear callee");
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
        for (port, &support) in port_supports.iter().enumerate() {
            ports_by_support[support.0 as usize].push(PortId(port as u32));
        }
        // An observed edge needs its holder in the predecessor even when two
        // independent supports only share a read of that holder.
        for (port, &support) in self.ports.iter().zip(port_supports.iter()) {
            if let EntryPort::Edge(holder, _) = *port {
                ports_by_support[support.0 as usize].push(holder);
            }
        }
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
        if structural_call_reach && linear.is_none() {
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
            ports: self.ports,
            port_supports,
            support_count,
            result_supports,
            ports_by_support,
            replay_supports: replay_supports.into_boxed_slice(),
            observations,
            validation_parameters: validation_parameters.into_boxed_slice(),
            #[cfg(test)]
            operations,
            operations_by_support: support_positions
                .into_iter()
                .map(|(key, positions)| (key, positions.into_boxed_slice()))
                .collect(),
            call_components,
            reach_supports,
            linear,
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
        if !self.linear || callee.linear.is_none() {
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
        let block_id = BlockId(call.site.0);
        let block = &self.checker.module.blocks[self.checker.block_index_by_id[&block_id]];
        let schedule = self.checker.module.side_table.call_operands();
        block
            .statements
            .get(call.site.1)
            .and_then(|statement| {
                schedule.at_dispatch(CallOperandDispatch::Statement(statement.id))
            })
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
                            self.demand_value(call.args[parameter], &[], DemandKind::Route, node);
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
                self.demand_value(actual, &[], DemandKind::Route, node);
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
            CallOperandStageKind::Whole => DemandKind::Retarget,
            CallOperandStageKind::ProjectedPin => DemandKind::Cell,
            _ => DemandKind::Value,
        };
        self.demand_value(stage.presentation, &[], demand, node);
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
            if let HirTerminator::If { condition, .. } = term {
                self.demand_value(*condition, &[], DemandKind::Value, first);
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
