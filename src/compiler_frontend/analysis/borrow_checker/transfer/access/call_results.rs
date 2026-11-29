//! Instantiate validated return shapes, or conservatively connect compatible opaque paths.

use super::super::layer::{
    LayerValueContext, Restriction, capture_copy, capture_resolved_allocations, cell_restriction,
    referent_restriction, resolve_place, stored_values,
};
use super::{CallArgumentTransfer, CallTransferContext};
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
#[cfg(feature = "detailed_timers")]
use crate::compiler_frontend::analysis::borrow_checker::BorrowTiming;
use crate::compiler_frontend::analysis::borrow_checker::state::CapturedValue;
use crate::compiler_frontend::analysis::borrow_checker::state::remap_dependencies;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, Coverage, DependencySet, ReceiverDependency, SmallSet, StoredValue, ValueAlt,
    ValueKind as PayloadKind,
    allocation_layer::bindings::{BindingAlt, BindingTarget, Origin},
    allocation_layer::identity::{AllocId, CellId, FieldKey, WrapperAge, WrapperId},
    allocation_layer::places::{AddressSet, PlaceResolution, ResolvedPlace},
    allocation_layer::publication::{FamilyMember, FamilyUpdate, PublicationCarriers, Replacement},
    allocation_layer::retirement::AllocationRetirement,
    layout::OrderKey,
    roots::RootSet,
    store::TypedStore,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::call_semantics::CallReturns;
use crate::compiler_frontend::analysis::borrow_checker::transfer::{
    BorrowTransferContext, InlineVec, InvokeLane, OperationView, SparseCall,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTypeIdentity, project_type_id_to_canonical_identity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::DiagnosticPlace;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::{
    ReadOnlyAccess, read_only_mutable_access,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::{ExternalReturnAlias, ExternalReturnSlot};
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::hir_datatypes::classify_hir_type;
use crate::compiler_frontend::hir::hir_side_table::HirLocalOriginKind;
use crate::compiler_frontend::hir::ids::HirValueId;
use crate::compiler_frontend::hir::statements::{
    CallOperandKey, CallOperandSiteId, HirLocalDestination,
};
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::public_call_summary::{CallField, CallFieldHir};
use crate::compiler_frontend::public_call_summary::{allocation_error, typed};
#[cfg(feature = "detailed_timers")]
use crate::timing::TimingMetric;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

pub(in crate::compiler_frontend::analysis::borrow_checker) fn capture_boundary_value(
    context: &BorrowTransferContext<'_>,
    view: super::super::super::OperationView<'_>,
    block: crate::compiler_frontend::hir::ids::BlockId,
    state: &mut BorrowState,
    value: crate::compiler_frontend::hir::ids::HirValueId,
) -> Result<CapturedValue, BorrowCheckError> {
    stored_values(
        &LayerValueContext {
            context,
            view,
            block_id: block,
            materialise_contents: true,
            materialise_replacement: false,
        },
        state,
        value,
        true,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) enum BoundaryChoice {
    Cell(CellId),
    View(AllocId),
    Expression(HirValueId),
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn boundary_choice(
    context: &BorrowTransferContext<'_>,
    view: super::super::super::OperationView<'_>,
    state: &BorrowState,
    expression: HirValueId,
    capture: &CapturedValue,
) -> (BoundaryChoice, Option<AddressSet>) {
    if let HirExpressionKind::Load(place) = &context.expressions.expression(expression).kind
        && let Some(place) = resolve_place(view, state, context.expressions, place)
        && let Some(cell) = place.address.definite()
    {
        return (BoundaryChoice::Cell(cell), Some(place.address));
    }
    if let [id] = capture.views.as_slice() {
        return (BoundaryChoice::View(*id), None);
    }
    (BoundaryChoice::Expression(expression), None)
}

/// Canonical predecessor observations. A wrapper, its terminal cell and its
/// value are independent observations, even when they share one local spelling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct EntryCapture {
    pub wrappers: SmallSet<WrapperId>,
    pub wrapper_coverage: Option<Coverage>,
    pub role: Option<typed::guard::Role>,
    pub writable: Option<bool>,
    pub address: Option<AddressSet>,
    /// This port observes a cell; intermediate wrapper facts are for guards,
    /// not targets that a certificate may link or rebind.
    pub cell_only: bool,
    pub route_wrapper: Option<WrapperId>,
    pub value: CapturedValue,
    pub allocation_coverage: Option<Coverage>,
    pub derivation: Option<WrapperId>,
    pub derivation_roots: Option<RootSet>,
    pub origin: Option<Origin>,
    pub roots: Option<RootSet>,
    pub ty: Option<TypeId>,
    pub authority: CapturedAuthority,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct CapturedAuthority {
    actor: Option<usize>,
    cell: Option<Restriction>,
    referent: Option<Restriction>,
}

impl CapturedAuthority {
    fn at_root(
        input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
        argument: HirValueId,
        place: Option<&PlaceResolution>,
        value: &CapturedValue,
    ) -> Self {
        let actor = place.map(|place| place.route.local);
        let cell = place.and_then(|place| {
            cell_restriction(place).or_else(|| {
                let actor = place.route.local;
                let inherited = input.context.expressions.expression(argument).value_kind
                    == ValueKind::Place
                    && !input.view.local_mutable[actor];
                inherited.then_some(Restriction {
                    kind: ReadOnlyAccess::Inherited,
                    source: Some(actor),
                })
            })
        });
        let referent = place
            .and_then(|place| place.content.as_ref())
            .and_then(|graph| referent_restriction(input.state, input.view.local_mutable, graph))
            .or(cell)
            .or_else(|| {
                value
                    .values
                    .iter()
                    .find(|value| !value.writable)
                    .map(|value| Restriction {
                        kind: ReadOnlyAccess::Inherited,
                        source: input.state.alloc_origin_local(value.id),
                    })
            });
        Self {
            actor,
            cell,
            referent,
        }
    }
}

/// Resolve declared selectors from the actual's captured local, not from a
/// receiving name or an ordinal in the caller's local layout.
#[cfg(test)]
pub(in crate::compiler_frontend::analysis::borrow_checker) fn capture_local_value_ports(
    state: &BorrowState,
    mutable: &[bool],
    ports: &[typed::EntryPort],
    actuals: &[(usize, TypeId)],
    field: impl Fn(TypeId, CallField) -> Option<(FieldKey, TypeId)>,
    allocation: impl Fn(TypeId) -> bool,
) -> Result<Vec<EntryCapture>, InfrastructureFailure> {
    ports
        .iter()
        .map(|port| {
            let typed::EntryPort::Value { parameter, path } = port else {
                return Err(allocation_error(
                    "value port capture requires a declared value path",
                ));
            };
            capture_local_value_port(
                state,
                mutable,
                *required(actuals.get(*parameter))?,
                path,
                &field,
                &allocation,
            )
        })
        .collect()
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn capture_local_value_port(
    state: &BorrowState,
    mutable: &[bool],
    (local, mut ty): (usize, TypeId),
    path: &[CallField],
    field: impl Fn(TypeId, CallField) -> Option<(FieldKey, TypeId)>,
    allocation: impl Fn(TypeId) -> bool,
) -> Result<EntryCapture, InfrastructureFailure> {
    let mut selectors = Vec::with_capacity(path.len());
    for &selector in path {
        let (key, child) = required(field(ty, selector))?;
        selectors.push(key);
        ty = child;
    }
    let mut place = state.resolve_place_path(local, mutable, selectors);
    let heap = allocation(ty);
    state.load_place_content(&mut place, mutable, !heap);
    let writable = cell_restriction(&place).is_none();
    let origin = place.captured_origin();
    let content = required(place.content)?;
    let coverage = content.holder_coverage();
    let value = if heap {
        capture_graph_values(content)
    } else {
        CapturedValue {
            alternatives: content.alternatives,
            ..Default::default()
        }
    };
    Ok(EntryCapture {
        ty: Some(ty),
        address: Some(place.address),
        value,
        allocation_coverage: heap.then_some(coverage),
        origin,
        derivation_roots: Some(state.derived_roots_from_source(local)),
        writable: Some(writable),
        ..Default::default()
    })
}

pub(super) fn capture_typed_actuals(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actuals: &mut CallActuals<'_>,
    ports: &[typed::EntryPort],
    site: Option<CallOperandSiteId>,
    check_permissions: bool,
) -> Result<InlineVec<EntryCapture>, BorrowCheckError> {
    use typed::EntryPort;
    #[cfg(feature = "detailed_timers")]
    let _capture_timing = input.context.timing.map(|timing| {
        timing.start(
            TimingMetric::FrontendBorrowConvergeCapture,
            TimingMetric::FrontendGeneratedBorrowCapture,
        )
    });
    let projection = input.projected_call.zip(input.call_components);
    let selected = |port: usize| {
        projection.is_none_or(|(projected, supports)| {
            projected
                .ports
                .get(port)
                .is_some_and(|owner| supports.contains(owner))
        })
    };
    let holders: InlineVec<_> = if projection.is_some() {
        ports
            .iter()
            .enumerate()
            .filter_map(|(port, entry)| match entry {
                EntryPort::Edge(holder, _) if selected(port) => Some(holder.0 as usize),
                _ => None,
            })
            .collect()
    } else {
        InlineVec::Empty
    };
    let mut captured: InlineVec<_> = ports.iter().map(|_| EntryCapture::default()).collect();
    for (at, port) in ports.iter().enumerate() {
        if !selected(at) && !holders.contains(&at) {
            continue;
        }
        let (parameter, selectors) = match port {
            EntryPort::Wrapper(index)
            | EntryPort::Immediate(index)
            | EntryPort::Terminal(index) => (*index, &[][..]),
            EntryPort::Value { parameter, path } => (*parameter, path.as_ref()),
            EntryPort::Edge(..) => continue,
        };
        let argument = actuals.argument(input, parameter)?.argument;
        let expression = input.context.expressions.expression(argument);
        let ty = expression.ty;
        let place_argument = matches!(expression.kind, HirExpressionKind::Load(_));
        let derivation_roots = matches!(port, EntryPort::Value { .. }).then(|| {
            super::alias_derivation_roots_from_expression(
                input.view,
                input.state,
                input.context.expressions,
                argument,
            )
        });
        let mut entry = {
            let actual = actuals.root_entry(input, parameter)?;
            let place = actual.place.as_ref().filter(|_| !actual.is_copy);
            let actual = actual
                .value
                .as_mut()
                .expect("demanded entry value was captured");
            let mut capture = EntryCapture {
                ty: Some(ty),
                value: actual.value.clone(),
                cell_only: matches!(port, EntryPort::Terminal(_)),
                derivation_roots,
                ..Default::default()
            };
            // Heap postconditions can retain a referent even when no write is
            // checked at this call. A scalar root has no such permission to keep.
            if actual.heap || check_permissions || !selectors.is_empty() {
                capture.authority = *actual.authority.get_or_insert_with(|| {
                    CapturedAuthority::at_root(input, argument, place, &actual.value)
                });
                capture
                    .value
                    .restrict_permission(capture.authority.referent.is_some());
            }
            if let Some(place) = place {
                capture.address = Some(place.address.clone());
                capture.origin = place.captured_origin();
                capture.derivation = capture
                    .origin
                    .map(|origin| origin.wrapper)
                    .or_else(|| place.projection_owner());
                capture.writable = Some(cell_restriction(place).is_none());
                let acquired = site.map_or(&[][..], |site| {
                    input.state.held_call_operand_wrappers(CallOperandKey {
                        site,
                        abi_slot: u32::try_from(parameter).expect("scheduled ABI slot fits u32"),
                    })
                });
                let wrapper = WrapperId::current(place.route.local);
                let wrappers = if acquired.is_empty() && !place.route.projected {
                    std::slice::from_ref(&wrapper)
                } else {
                    acquired
                };
                if input.stats.sparse
                    && !place.route.projected
                    && matches!(port, EntryPort::Immediate(_) | EntryPort::Terminal(_))
                {
                    capture.route_wrapper = match wrappers {
                        [owner] if !owner.is_call_owned() => Some(*owner),
                        _ => None,
                    };
                }
                if !wrappers.is_empty() {
                    let mut coverage = Coverage::Complete;
                    let mut role = None;
                    let mut uniform_role = true;
                    let immediate_port = matches!(port, EntryPort::Immediate(_));
                    for &wrapper in wrappers {
                        let binding = input.state.boundary_binding(wrapper);
                        if binding.coverage == Coverage::Partial {
                            coverage = Coverage::Partial;
                        }
                        for alt in binding.alternatives {
                            let (alternative, immediate) = match alt.target {
                                BindingTarget::OwnSlot => (typed::guard::Role::Slot, Some(wrapper)),
                                BindingTarget::Link(id) => {
                                    (typed::guard::Role::WholeAlias, Some(id))
                                }
                                BindingTarget::Projected(..) => {
                                    (typed::guard::Role::ProjectedAlias, None)
                                }
                            };
                            uniform_role &= *role.get_or_insert(alternative) == alternative;
                            if immediate_port {
                                if let Some(immediate) = immediate {
                                    capture.wrappers.insert(immediate);
                                } else if input.stats.sparse {
                                    coverage = Coverage::Partial;
                                }
                            }
                        }
                    }
                    if coverage == Coverage::Complete && uniform_role {
                        capture.role = role;
                    }
                    if immediate_port {
                        capture.wrapper_coverage = Some(coverage);
                    } else {
                        capture.wrappers = wrappers.iter().copied().collect();
                        capture.wrapper_coverage = Some(Coverage::Complete);
                    }
                } else if place.route.projected {
                    capture.role = Some(typed::guard::Role::ProjectedAlias);
                }
            } else if !input.stats.sparse || !place_argument {
                capture.role = Some(typed::guard::Role::Slot);
            }
            if actual.heap {
                capture.allocation_coverage =
                    Some(place.and_then(|place| place.content.as_ref()).map_or_else(
                        || ResolvedPlace::from_capture(&capture.value).holder_coverage(),
                        ResolvedPlace::holder_coverage,
                    ));
            }
            capture
        };
        if matches!(port, EntryPort::Terminal(_)) && entry.address.is_none() {
            // An rvalue has no caller cell. A place omitted by the sparse
            // projection may still designate storage we cannot observe.
            let coverage = if place_argument {
                Coverage::Partial
            } else {
                Coverage::Complete
            };
            entry.address = Some(AddressSet::from_cells([], coverage));
        }
        for &selector in selectors {
            entry = capture_entry_edge(
                input.context,
                input.state,
                input.view.local_mutable,
                &entry,
                selector,
            )?;
        }
        captured[at] = entry;
    }
    for (at, port) in ports.iter().enumerate() {
        if selected(at)
            && let EntryPort::Edge(holder, selector) = port
        {
            captured[at] = capture_entry_edge(
                input.context,
                input.state,
                input.view.local_mutable,
                &captured[holder.0 as usize],
                *selector,
            )?;
            captured[at].cell_only = true;
        }
    }
    Ok(captured)
}

fn capture_entry_edge(
    context: &BorrowTransferContext<'_>,
    state: &BorrowState,
    mutable: &[bool],
    entry: &EntryCapture,
    selector: CallField,
) -> Result<EntryCapture, BorrowCheckError> {
    let (key, ty) = boundary_child(context, required(entry.ty)?, selector)?;
    let mut graph = ResolvedPlace::from_capture(&entry.value);
    if let Some(coverage) = entry.allocation_coverage {
        graph.coverage = coverage;
    }
    if let Some(restriction) = entry.authority.referent {
        graph.readonly = true;
        graph.readonly_retained = restriction.kind == ReadOnlyAccess::RetainedReference;
        graph.readonly_source = restriction.source;
    }
    let mut address = AddressSet::from_cells(
        graph
            .ids
            .iter()
            .chain(&graph.views)
            .map(|&id| CellId::Projected(id, key)),
        graph.holder_coverage(),
    );
    state.capture_holder_views(&mut address, &graph.views);
    if matches!(address.cells(), [CellId::Projected(holder, _)] if state.alloc_singular(*holder)) {
        address = address.with_singleton_proof();
    }
    let allocation = heap_type(context, ty)?;
    let (value, coverage, referent) = if allocation {
        step_graph(state, mutable, &mut graph, key);
        let coverage = graph.holder_coverage();
        let referent = referent_restriction(state, mutable, &graph);
        let mut value = capture_graph_values(graph);
        value.restrict_permission(referent.is_some());
        (value, Some(coverage), referent)
    } else {
        (state.capture_scalar_projection(&graph, key), None, None)
    };
    Ok(EntryCapture {
        address: Some(address),
        value,
        ty: Some(ty),
        allocation_coverage: coverage,
        writable: entry.writable,
        origin: entry.origin,
        derivation: entry.derivation,
        derivation_roots: entry.derivation_roots.clone(),
        authority: CapturedAuthority {
            actor: entry.authority.actor,
            cell: entry.authority.referent,
            referent,
        },
        ..Default::default()
    })
}
impl Default for EntryCapture {
    fn default() -> Self {
        Self {
            wrappers: SmallSet::Empty,
            wrapper_coverage: None,
            role: None,
            writable: None,
            address: None,
            cell_only: false,
            route_wrapper: None,
            value: CapturedValue::default(),
            allocation_coverage: None,
            derivation: None,
            derivation_roots: None,
            origin: None,
            roots: None,
            ty: None,
            authority: CapturedAuthority::default(),
        }
    }
}

type ReachTypes = FxHashMap<TypeId, ReachType>;
type CallSite = (crate::compiler_frontend::hir::ids::BlockId, OrderKey);
type PresentationSite = (CallSite, InlineVec<typed::SupportId>);

#[derive(Default)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct TypedCallCache {
    reach: RefCell<FxHashMap<InlineVec<TypeId>, Rc<ReachTypes>>>,
    bases: RefCell<FxHashMap<PresentationSite, Rc<[typed::guard::Predicate]>>>,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct SparseActuals {
    entries: InlineVec<EntryCapture>,
    parameters: InlineVec<TypeId>,
    basis: Option<Rc<[typed::guard::Predicate]>>,
    selection: Option<Box<[typed::SupportId]>>,
}

pub(in crate::compiler_frontend::analysis::borrow_checker) struct CallMatchSite<'a, 'hir> {
    pub context: &'a BorrowTransferContext<'hir>,
    pub state: &'a BorrowState,
    pub operations: OperationView<'a>,
    pub block: crate::compiler_frontend::hir::ids::BlockId,
    pub order: OrderKey,
}

struct CallerMatch<'a, 'hir> {
    state: &'a BorrowState,
    context: &'a BorrowTransferContext<'hir>,
    actuals: &'a [EntryCapture],
    retained: BTreeMap<&'a typed::ObjectRef, EntryCapture>,
    result_types: &'a [TypeId],
    local_mutable: &'a [bool],
    reach: Option<ReachLayout>,
}

impl MatchInput for CallerMatch<'_, '_> {
    fn state(&self) -> &BorrowState {
        self.state
    }

    fn entry(&self, port: typed::PortId) -> Option<&EntryCapture> {
        self.actuals.get(port.0 as usize)
    }

    fn retained(&self, object: &typed::ObjectRef) -> Option<&EntryCapture> {
        self.retained.get(object)
    }

    fn field(&self, holder: TypeId, selector: CallField) -> Option<FieldKey> {
        boundary_child(self.context, holder, selector)
            .ok()
            .map(|(key, _)| key)
    }

    fn reach_layout(&self) -> Option<&ReachLayout> {
        self.reach.as_ref()
    }

    fn local_mutable(&self) -> &[bool] {
        self.local_mutable
    }

    fn field_value_type(&self, holder: TypeId, selector: CallField) -> Option<TypeId> {
        boundary_child(self.context, holder, selector)
            .ok()
            .map(|(_, ty)| ty)
    }

    fn result_type(&self, slot: usize) -> Option<TypeId> {
        self.result_types.get(slot).copied()
    }
}

pub(super) fn match_call_actuals(
    input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
    entries: &[EntryCapture],
    parameters: &[TypeId],
    result_types: &[TypeId],
    lane: &typed::lane::Lane,
    error: bool,
) -> Result<MatchedLane, BorrowCheckError> {
    with_call_match(
        CallMatchSite {
            context: input.context,
            state: input.state,
            operations: input.view,
            block: input.block_id,
            order: input.current_order,
        },
        entries,
        parameters,
        result_types,
        lane,
        error,
        input.call_components,
        false,
        |matched| {
            match_selected_lane(
                matched,
                lane,
                input.call_components,
                #[cfg(feature = "detailed_timers")]
                input.context.timing,
            )
        },
    )
}

pub(super) fn prepare_sparse_actuals(
    input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
    entries: InlineVec<EntryCapture>,
    parameters: InlineVec<TypeId>,
    facts: &typed::TypedCallAllocationFacts,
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
        selection: if input.stats.schedule_only {
            Some(Box::new([]))
        } else {
            input.call_components.map(Into::into)
        },
    })
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn visit_sparse_call(
    site: CallMatchSite<'_, '_>,
    call: &SparseCall,
    mut visit: impl FnMut(SparseTuple) -> Result<(), InfrastructureFailure>,
) -> Result<(), BorrowCheckError> {
    let actuals = &call.actuals;
    let selection = actuals.selection.as_deref();
    with_call_match(
        site,
        &actuals.entries,
        &actuals.parameters,
        &call.result_types,
        &call.lane,
        call.error,
        selection,
        true,
        |matched| {
            visit_sparse_tuples(
                matched,
                &call.lane,
                actuals.basis.as_deref().unwrap_or_default(),
                selection,
                |conditions, posts| visit(SparseTuple { posts, conditions }),
            )
        },
    )
}

fn post_needs_reach_layout(post: &typed::Post) -> bool {
    use typed::{
        BindingPost, CellPost, FamilyPost, ReceiverDependency, ScalarSource, ScalarSourceBound,
        ValueSource,
    };
    let bounded = |deps: &[ReceiverDependency]| {
        deps.iter()
            .any(|dep| matches!(dep, ReceiverDependency::Unresolved(_)))
    };
    let bounded_value = |value: &typed::ValueRef| {
        matches!(
            value.source,
            ValueSource::Scalar(ScalarSource::Unresolved(ScalarSourceBound::Reach(_)))
        ) || bounded(&value.dependencies)
    };
    post.coverage != typed::Coverage::Complete
        || post.retained.iter().any(|(object, _)| object.is_family())
        || post.bindings.iter().any(|(_, edit)| match edit {
            BindingPost::OwnSlot => false,
            BindingPost::Link(_, route) | BindingPost::Projected(_, route) => {
                bounded(&route.dependencies)
            }
        })
        || post.cells.iter().any(|(_, edit)| {
            let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = edit;
            values.iter().flatten().any(bounded_value)
        })
        || post.families.iter().any(|(_, edit)| {
            let (FamilyPost::Extend(members) | FamilyPost::ReplaceAll(members)) = edit;
            members.iter().any(|(value, _)| bounded_value(value))
        })
        || post.results.iter().any(|(_, value)| bounded_value(value))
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

#[allow(clippy::too_many_arguments)]
fn with_call_match<R>(
    site: CallMatchSite<'_, '_>,
    entries: &[EntryCapture],
    parameters: &[TypeId],
    result_types: &[TypeId],
    lane: &typed::lane::Lane,
    error: bool,
    selection: Option<&[typed::SupportId]>,
    sparse: bool,
    run: impl FnOnce(&CallerMatch<'_, '_>) -> Result<R, InfrastructureFailure>,
) -> Result<R, BorrowCheckError> {
    let CallMatchSite {
        context,
        state,
        operations,
        block,
        order,
    } = site;
    #[cfg(feature = "detailed_timers")]
    let _match_timing = context.timing.map(|timing| {
        timing.start(
            TimingMetric::FrontendBorrowConvergeMatch,
            TimingMetric::FrontendGeneratedBorrowMatch,
        )
    });
    let reach_only = selection == Some(&[]);
    let mut needs_layout = false;
    let mut retained = BTreeMap::new();
    if !reach_only {
        lane.visit_products(|guarded, product| {
            for component in selected_components(product, selection) {
                let isolate_results = !sparse && (component.alternatives.len() > 1 || guarded);
                for post in &component.alternatives {
                    needs_layout = needs_layout
                        || post_needs_reach_layout(post)
                        || isolate_results
                            && post.results.iter().any(|(_, value)| {
                                matches!(
                                    value.source,
                                    typed::ValueSource::Allocation(typed::ObjectRef::Exact(_))
                                )
                            });
                    for (object, identity) in &post.retained {
                        retained.entry(object).or_insert(identity.as_ref());
                    }
                }
            }
            Ok::<_, BorrowCheckError>(())
        })?;
    }
    let reach = if needs_layout {
        Some(ReachLayout {
            types: reachable_call_types(context, entries, parameters, result_types)?,
            error,
        })
    } else {
        None
    };
    let retained = retained
        .into_iter()
        .filter_map(|(object, identity)| {
            let ty = retained_type(
                context,
                parameters,
                result_types,
                object,
                identity,
                reach.as_ref().map(|layout| &*layout.types),
            )?;
            let summarized = object.is_family();
            let capture = match object.retained_kind()? {
                typed::StorageKind::Allocation => {
                    let id = if let typed::ObjectRef::RoutedFamily(anchor, _) = object {
                        state.routed_call_family_id(order, error, anchor, ty.0)
                    } else if summarized {
                        state.typed_call_family_id(order, error, ty.0)
                    } else {
                        state.call_site_id(
                            order,
                            error,
                            state.call_export_coordinate(object),
                            false,
                            block,
                            operations.block_successors,
                        )
                    };
                    EntryCapture {
                        value: CapturedValue::new(
                            vec![StoredValue { id, writable: true }],
                            Vec::new(),
                        ),
                        allocation_coverage: Some(Coverage::Complete),
                        writable: Some(true),
                        ty: Some(ty),
                        ..Default::default()
                    }
                }
                typed::StorageKind::Wrapper => {
                    let id = state.call_wrapper_id(
                        order,
                        error,
                        state.call_export_coordinate(object),
                        summarized,
                        block,
                        operations.block_successors,
                    );
                    EntryCapture {
                        wrappers: SmallSet::One(id),
                        wrapper_coverage: Some(Coverage::Complete),
                        address: Some(AddressSet::from_cells(
                            [CellId::Slot(id)],
                            Coverage::Complete,
                        )),
                        origin: Some(Origin {
                            wrapper: id,
                            owner: None,
                            isolated: false,
                        }),
                        writable: Some(true),
                        ty: Some(ty),
                        ..Default::default()
                    }
                }
            };
            Some((object, capture))
        })
        .collect();
    run(&CallerMatch {
        state,
        context,
        actuals: entries,
        retained,
        result_types,
        local_mutable: operations.local_mutable,
        reach,
    })
    .map_err(Into::into)
}

pub(super) fn account_permissions(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    facts: &typed::TypedCallAllocationFacts,
    entries: &[EntryCapture],
    args: &[CallArgumentTransfer],
    site: Option<CallOperandSiteId>,
) -> Result<(), BorrowCheckError> {
    use typed::PermissionTarget;
    let context = input.context;
    let mutable = input.view.local_mutable;
    let matched = CallerMatch {
        state: input.state,
        context,
        actuals: entries,
        retained: BTreeMap::new(),
        result_types: &[],
        local_mutable: mutable,
        reach: None,
    };
    let authored = site
        .and_then(|site| context.call_operands?.site(site))
        .and_then(|site| site.authored_slots());
    let mut first_error: Option<(usize, usize, Option<usize>, super::layer::Restriction)> = None;
    let mut layout = None;
    let projection = input.projected_call;
    if let Some(projection) = projection {
        for condition in &projection.observed {
            if returns_in_presentation(&matched, &[condition], true, None)? {
                input.stats.returning_conditions.insert(condition.clone());
            }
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
        if input.permissions.is_none()
            && super::root_permission_already_checked(
                &requirement.target,
                &facts.ports,
                args,
                context,
            )
        {
            continue;
        }
        let mut conditioned = BTreeSet::new();
        let mut permissions = input.permissions.as_mut().map(|(entries, targets)| {
            (
                *entries,
                if foreign.is_some() {
                    &mut conditioned
                } else {
                    &mut **targets
                },
            )
        });
        visit_permission_presentations(&matched, requirement, |presentation| {
            for &port in requirement.target.roots() {
                let projected = project_permission_entry(presentation, &facts.ports, port)?;
                let entry = required(projected.as_ref().or_else(|| presentation.entry(port)))?;
                let ty = required(entry.ty)?;
                let parameter = port.parameter(&facts.ports);
                let restriction = match &requirement.target {
                    PermissionTarget::Cell(_) => {
                        let address = required(entry.address.as_ref())?;
                        super::record_cells(
                            context,
                            matched.state,
                            &mut permissions,
                            address.cells(),
                            address.holder_views(),
                            ty,
                        )?;
                        entry.authority.cell
                    }
                    PermissionTarget::Referent(_) => {
                        if let Some(address) = &entry.address {
                            super::record_projected_holder(
                                context,
                                matched.state,
                                &mut permissions,
                                address,
                                ty,
                            )?;
                        }
                        super::record_referents(
                            context,
                            matched.state,
                            &mut permissions,
                            &entry.value.values,
                            &entry.value.views,
                            ty,
                        )?;
                        entry.authority.referent
                    }
                    PermissionTarget::Reach(bound) => {
                        if layout.is_none() {
                            layout = Some(reachable_call_types(context, entries, &[], &[])?);
                        }
                        visit_permission_reach(
                            &matched,
                            layout.as_deref().unwrap(),
                            bound,
                            entry,
                            &mut permissions,
                        )?
                    }
                };
                if let Some(restriction) = restriction
                    && input.validation.is_some()
                {
                    let order = authored
                        .and_then(|slots| slots.iter().position(|&slot| slot as usize == parameter))
                        .unwrap_or(parameter);
                    if first_error.is_none_or(|(first, ..)| order < first) {
                        first_error = Some((order, parameter, entry.authority.actor, restriction));
                    }
                }
            }
            Ok::<_, BorrowCheckError>(())
        })?;
        if let Some(prefix) = foreign.filter(|_| !conditioned.is_empty()) {
            input
                .stats
                .conditioned_permissions
                .entry(prefix.clone())
                .or_default()
                .append(&mut conditioned);
        }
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
                    HirLocalOriginKind::CompilerTemp | HirLocalOriginKind::CompilerFreshMutableArg
                )
            )
        });
        return Err(if let Some(actor) = actor {
            let location = input.location;
            let check = super::call_check_context(input, issue, location, Some(actor));
            super::read_only_access_error(&check, actor, restriction.kind, restriction.source)
        } else {
            let source = restriction
                .source
                .map(|index| context.diagnostics.local_place(input.view.local_ids[index]));
            read_only_mutable_access(DiagnosticPlace::Unknown, restriction.kind, source, issue)
                .into()
        });
    }
    Ok(())
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn visit_permission_presentations<
    I: MatchInput,
    E: From<InfrastructureFailure>,
>(
    input: &I,
    requirement: &typed::PermissionRequirement,
    mut visit: impl FnMut(&GuardPresentation<'_, I>) -> Result<(), E>,
) -> Result<(), E> {
    let guard = requirement.guard.literals();
    for &(predicate, truth) in guard {
        if observe_typed_guard(input, predicate)?.is_some_and(|actual| actual != truth) {
            return Ok(());
        }
    }
    let Some(prefix) = &requirement.prefix else {
        if let Some(presentation) = guard_presentation(input, guard, &[], false)? {
            visit(&presentation)?;
        }
        return Ok(());
    };

    let local =
        typed::lane::Lane::guarded(requirement.guard.clone(), typed::lane::Product::default());
    let mut factors = vec![&local];
    prefix.visit_factors(|factor| factors.push(factor));
    let groups = substituted_guard_groups(input, &factors, requirement.target.roots())?;
    for group in &groups[1..] {
        if !returns_in_presentation(input, group, false, None)? {
            return Ok(());
        }
    }
    // A permission presentation refines the actual's authority. Drop absorbed
    // tests before visiting it so redundant literals cannot restrict that authority.
    let subject = joint_guard_group(&groups[0]);
    typed::lane::Lane::visit_compatible_guards(
        [subject.as_ref()],
        |predicate| Ok::<_, E>(observe_typed_guard(input, predicate)?),
        |path| {
            if let Some(presentation) = guard_presentation(input, path, &[], false)? {
                visit(&presentation)?;
            }
            Ok(())
        },
    )
}

fn joint_guard_group<'a>(group: &[&'a typed::lane::Lane]) -> Cow<'a, typed::lane::Lane> {
    match group {
        [only] => Cow::Borrowed(only),
        _ => Cow::Owned(typed::lane::Lane::compose_joint(group)),
    }
}

fn returns_in_presentation(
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
fn relevant_caller_groups<'l>(
    input: &impl MatchInput,
    lane: &'l typed::lane::Lane,
    selection: Option<&[typed::SupportId]>,
    basis: Option<&[typed::guard::Predicate]>,
) -> Result<Option<InlineVec<Cow<'l, typed::lane::Lane>>>, InfrastructureFailure> {
    let factors = lane.factors();
    if factors.len() < 2 {
        return Ok(Some(InlineVec::One(Cow::Borrowed(lane))));
    }
    let factors: Vec<_> = factors.iter().collect();
    let mut selected = InlineVec::Empty;
    for group in substituted_guard_groups(input, &factors, &[])? {
        let mut observed = false;
        for factor in &group {
            factor.visit_products(|_, product| {
                observed |= selected_components(product, selection).next().is_some();
                Ok::<_, InfrastructureFailure>(())
            })?;
        }
        if observed {
            selected.push(joint_guard_group(&group));
        } else if !returns_in_presentation(input, &group, basis.is_some(), basis)? {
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
    permissions: &mut super::PermissionSink<'_>,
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
        super::record_cells(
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
            if bound.region == ReachKind::Referent && includes(ty) {
                super::record_referents(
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
                    super::record_cells(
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
                        values.views.clone(),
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

fn reachable_call_types(
    context: &BorrowTransferContext<'_>,
    entries: &[EntryCapture],
    parameters: &[TypeId],
    results: &[TypeId],
) -> Result<Rc<ReachTypes>, BorrowCheckError> {
    let roots: InlineVec<_> = entries
        .iter()
        .filter_map(|entry| entry.ty)
        .chain(parameters.iter().chain(results).copied())
        .collect();
    // Only immutable structural data from the caller type environment is
    // cached here. Selected products and retained exports are still per lane.
    let mut cache = context.typed_call_cache.reach.borrow_mut();
    if let Some(types) = cache.get(&roots) {
        return Ok(Rc::clone(types));
    }
    let types = context.type_environment;
    let mut reachable = roots.clone();
    let mut layout = FxHashMap::default();
    while let Some(ty) = reachable.pop() {
        if layout.contains_key(&ty) {
            continue;
        }
        let allocation = heap_type(context, ty)?;
        let mut children = Vec::new();
        if allocation {
            CallField::for_each_child(ty, types, |selector, child| {
                let (key, _) = boundary_child(context, ty, selector)?;
                children.push((key, child));
                reachable.push(child);
                Ok::<(), BorrowCheckError>(())
            })?;
        }
        let identity =
            project_type_id_to_canonical_identity(ty, types, &context.type_projection).ok();
        layout.insert(
            ty,
            ReachType {
                identity,
                allocation,
                children,
            },
        );
    }
    let layout = Rc::new(layout);
    cache.insert(roots, Rc::clone(&layout));
    Ok(layout)
}

fn retained_type(
    context: &BorrowTransferContext<'_>,
    parameters: &[TypeId],
    results: &[TypeId],
    object: &typed::ObjectRef,
    witness: Option<&CanonicalTypeIdentity>,
    layout: Option<&ReachTypes>,
) -> Option<TypeId> {
    use typed::{ExportPort, ObjectRef};
    let endpoint = match object {
        ObjectRef::Exact(ExportPort::Result(path)) => results
            .get(path.slot)
            .copied()
            .map(|root| (root, path.path.as_slice())),
        ObjectRef::Exact(ExportPort::Cell(path)) => parameters
            .get(path.index)
            .copied()
            .map(|root| (root, path.path.as_slice())),
        ObjectRef::Exact(ExportPort::Binding(index) | ExportPort::PrivateTerminal(index)) => {
            parameters.get(*index).copied().map(|root| (root, &[][..]))
        }
        _ => None,
    };
    if let Some((mut ty, path)) = endpoint {
        for &selector in path {
            ty = selector.type_child(ty, context.type_environment)?;
        }
        Some(ty)
    } else {
        let identity = match object {
            ObjectRef::Family(_, identity) | ObjectRef::RoutedFamily(_, identity) => identity,
            _ => witness?,
        };
        layout?
            .iter()
            .find_map(|(&ty, shape)| (shape.identity.as_ref() == Some(identity)).then_some(ty))
    }
}

pub(in crate::compiler_frontend::analysis::borrow_checker) trait MatchInput {
    fn state(&self) -> &BorrowState;
    fn entry(&self, port: typed::PortId) -> Option<&EntryCapture>;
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
    Family {
        receivers: Vec<AllocId>,
        coverage: Coverage,
        key: FieldKey,
        replace: Replacement,
        members: Vec<FamilyMember>,
    },
    RouteCell(TypedStore),
    RouteFamily {
        receivers: Vec<AllocId>,
        key: FieldKey,
        members: Vec<FamilyMember>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct CapturedUncertainty {
    pub bindings: Vec<CapturedBinding>,
    pub edits: Vec<CapturedEdit>,
    pub results: Vec<(usize, CapturedValue)>,
    pub reaches: Vec<CapturedReach>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct ReachType {
    pub identity: Option<crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity>,
    pub allocation: bool,
    pub children: Vec<(FieldKey, TypeId)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct ReachLayout {
    pub types: Rc<ReachTypes>,
    pub error: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct CapturedReach {
    destination: typed::OpaqueDestination,
    layout: ReachLayout,
    roots: Vec<EntryCapture>,
    sources: CapturedSources,
    locations: Vec<(TypeId, AddressSet)>,
    results: Vec<(usize, TypeId)>,
}

/// A clause reads the matched predecessor, not stores made by its known
/// prefix or by another opaque destination in the tuple.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct CapturedSources {
    values: FxHashMap<TypeId, CapturedValue>,
    dependencies: DependencySet,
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
pub(in crate::compiler_frontend::analysis::borrow_checker) struct CorrelatedResultViews {
    layout: ReachLayout,
    row: u32,
    support: typed::SupportId,
    results: Vec<(usize, TypeId)>,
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
                    for child_view in child_graph.views {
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
                                || state.retained_lazy_child(id, field).is_some()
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

/// Keep independent supports separate; callers need not enumerate their product.
pub(in crate::compiler_frontend::analysis::borrow_checker) type MatchedLane = Vec<MatchedStratum>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) enum CapturedLane {
    Single(CapturedPost),
    Matched(MatchedLane),
}

impl CapturedPosts for CapturedLane {
    fn posts(&self) -> impl Iterator<Item = &CapturedPost> {
        let (single, matched) = match self {
            Self::Single(post) => (Some(post), &[][..]),
            Self::Matched(lane) => (None, lane.as_slice()),
        };
        single.into_iter().chain(matched.iter().flat_map(|stratum| {
            stratum
                .components
                .iter()
                .flat_map(|component| component.alternatives.iter())
        }))
    }

    fn remap(&mut self, state: &BorrowState, retirement: AllocationRetirement) {
        match self {
            Self::Single(post) => post.remap(state, retirement),
            Self::Matched(lane) => lane.remap(state, retirement),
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
        }
    }
}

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

trait PostAlternatives {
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
        if post.has_collisions(state) {
            post.to_mut().weaken_writes();
        }
        Self::apply_post(post, state, mutable, order)
    }
}

impl CapturedPosts for InlineVec<CapturedPost> {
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

pub(in crate::compiler_frontend::analysis::borrow_checker) fn has_effects(
    tuple: &[CapturedPost],
) -> bool {
    tuple.iter().any(|post| {
        !post.bindings.is_empty()
            || !post.edits.is_empty()
            || !post.results.is_empty()
            || post.uncertainty.is_some()
            || post.result_views.is_some()
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct SparseTuple {
    pub posts: InlineVec<CapturedPost>,
    pub conditions: InlineVec<GuardCondition>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) enum GuardCondition {
    Allocation(CellId, SmallSet<AllocId>),
    Scalar(CellId, SmallSet<usize>),
    Binding(WrapperId, SmallSet<BindingTarget>),
}

impl GuardCondition {
    fn key(&self) -> (CellId, u8) {
        match self {
            Self::Allocation(cell, _) => (*cell, 0),
            Self::Scalar(cell, _) => (*cell, 1),
            Self::Binding(wrapper, _) => (CellId::Slot(*wrapper), 2),
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn apply(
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

fn selected_components<'a>(
    product: &'a typed::lane::Product,
    selection: Option<&'a [typed::SupportId]>,
) -> impl Iterator<Item = &'a typed::lane::Component> {
    product.components().iter().filter(move |component| {
        selection.is_none_or(|supports| supports.contains(&component.support))
    })
}

/// Visit one simultaneous tuple at a time. Decisions and captures use the
/// same presentation even when the current lane has compressed its guards.
pub(in crate::compiler_frontend::analysis::borrow_checker) fn visit_sparse_tuples<I: MatchInput>(
    input: &I,
    lane: &typed::lane::Lane,
    basis: &[typed::guard::Predicate],
    selection: Option<&[typed::SupportId]>,
    mut visit: impl FnMut(
        InlineVec<GuardCondition>,
        InlineVec<CapturedPost>,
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
    let mut emit = |conditions, mut posts: InlineVec<CapturedPost>| {
        weaken_product_collisions(input.state(), &mut posts);
        visit(conditions, posts)
    };
    if active.is_empty() && lane.factors().len() > 1 {
        return visit_sparse_groups(input, lane, basis, selection, &mut emit);
    }
    visit_sparse_lane(
        input,
        lane,
        basis,
        &active,
        selection,
        &mut |presentation, _, posts| match presentation.exact_conditions() {
            Some(conditions) => emit(conditions, posts),
            None => Ok(()),
        },
    )
}

fn visit_sparse_groups<I: MatchInput>(
    input: &I,
    lane: &typed::lane::Lane,
    basis: &[typed::guard::Predicate],
    selection: Option<&[typed::SupportId]>,
    visit: &mut impl FnMut(
        InlineVec<GuardCondition>,
        InlineVec<CapturedPost>,
    ) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    let Some(groups) = relevant_caller_groups(input, lane, selection, Some(basis))? else {
        return Ok(());
    };
    match groups {
        InlineVec::Empty => visit(InlineVec::Empty, InlineVec::Empty),
        InlineVec::One(group) => visit_sparse_lane(
            input,
            &group,
            basis,
            &[],
            selection,
            &mut |presentation, _, posts| match presentation.exact_conditions() {
                Some(conditions) => visit(conditions, posts),
                None => Ok(()),
            },
        ),
        InlineVec::Many(groups) => {
            let mut tables = Vec::with_capacity(groups.len());
            for group in groups {
                let mut classes: Vec<SparseGroupRow> = Vec::new();
                visit_sparse_lane(
                    input,
                    &group,
                    basis,
                    &[],
                    selection,
                    &mut |presentation, components, posts| {
                        let supports = || components.iter().map(|component| component.support);
                        if let Some(conditions) = presentation.exact_conditions()
                            && !classes.iter().any(|row| {
                                row.conditions == conditions
                                    && row
                                        .posts
                                        .iter()
                                        .map(|(support, post)| (*support, post))
                                        .eq(supports().zip(posts.iter()))
                            })
                        {
                            classes.push(SparseGroupRow {
                                conditions,
                                posts: supports().zip(posts).collect(),
                            });
                        }
                        Ok(())
                    },
                )?;
                if classes.is_empty() {
                    return Ok(());
                }
                tables.push((0, classes));
            }
            visit_sparse_group_product(tables, visit)
        }
    }
}

struct SparseGroupRow {
    conditions: InlineVec<GuardCondition>,
    posts: Vec<(typed::SupportId, CapturedPost)>,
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
fn visit_sparse_group_product(
    mut tables: Vec<(usize, Vec<SparseGroupRow>)>,
    visit: &mut impl FnMut(
        InlineVec<GuardCondition>,
        InlineVec<CapturedPost>,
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
        for (index, rows) in &mut tables {
            // Substituted route incidence puts every shared condition key in one group.
            if last {
                let row = rows.pop().expect("each sparse group has a row");
                conditions.extend(row.conditions);
                posts.extend(row.posts);
            } else {
                let row = &rows[*index];
                conditions.extend(row.conditions.iter().cloned());
                posts.extend(row.posts.iter().cloned());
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

fn visit_sparse_lane<I: MatchInput>(
    input: &I,
    lane: &typed::lane::Lane,
    basis: &[typed::guard::Predicate],
    active: &[typed::guard::Predicate],
    selection: Option<&[typed::SupportId]>,
    visit: &mut impl FnMut(
        &GuardPresentation<'_, I>,
        &[&typed::lane::Component],
        InlineVec<CapturedPost>,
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
            &mut |presentation, posts| visit(presentation, &components, posts),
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
                lane.visit_compatible(
                    |predicate| {
                        #[cfg(feature = "benchmark_counters")]
                        add_frontend_counter(FrontendCounter::BorrowMatcherGuardTests, 1);
                        if let Some(truth) = typed::guard::Guard::implied_by(path, predicate) {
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
                                .filter(|&(test, _)| {
                                    typed::guard::Guard::implied_by(path, test).is_none()
                                })
                                .collect();
                            if !residual.is_empty()
                                && typed::guard::Guard::new(path.iter().chain(&*residual).copied())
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
                            &mut |presentation, posts| visit(presentation, &components, posts),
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
        if let Some(truth) = typed::guard::Guard::implied_by(path, predicate) {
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
        InlineVec<CapturedPost>,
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
                                alt.kind == PayloadKind::Scalar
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
        capture_sparse_tuple(input, rows, visit)
    } else {
        visit_sparse_values(input, &ports, &mut InlineVec::Empty, &mut |presentation| {
            capture_sparse_tuple(presentation, rows, visit)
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
        let TransportChoice::Allocation(id) = choice else { return None };
        let prior = input.entry(prior)?;
        let same_cell = entry.address.as_ref().and_then(AddressSet::definite).is_some_and(|cell| {
            prior.address.as_ref().and_then(AddressSet::definite) == Some(cell)
        });
        (same_cell || matches!(entry.value.views.as_slice(), [view] if prior.value.views.as_slice() == [*view]))
            .then_some(id)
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

fn capture_sparse_tuple<I: MatchInput>(
    input: &GuardPresentation<'_, I>,
    rows: &[&typed::Post],
    visit: &mut impl FnMut(
        &GuardPresentation<'_, I>,
        InlineVec<CapturedPost>,
    ) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    let mut tuple = InlineVec::Empty;
    for &post in rows {
        #[cfg(feature = "benchmark_counters")]
        add_frontend_counter(FrontendCounter::BorrowCapturePostVisits, 1);
        tuple.push(capture_typed_post(input, post)?);
    }
    visit(input, tuple)
}

fn capture_row(
    input: &impl MatchInput,
    support: typed::SupportId,
    post: &typed::Post,
    isolate_results: bool,
) -> Result<CapturedPost, InfrastructureFailure> {
    #[cfg(feature = "benchmark_counters")]
    add_frontend_counter(FrontendCounter::BorrowCapturePostVisits, 1);
    let mut captured = capture_typed_post(input, post)?;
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

fn match_selected_lane(
    input: &impl MatchInput,
    lane: &typed::lane::Lane,
    selection: Option<&[typed::SupportId]>,
    #[cfg(feature = "detailed_timers")] timing: Option<BorrowTiming>,
) -> Result<MatchedLane, InfrastructureFailure> {
    let Some(groups) = relevant_caller_groups(input, lane, selection, None)? else {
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
            capture_joint_post(input, guard, &choices, &mut Vec::new(), false, &mut capture)?;
        }
        components.push(MatchedComponent {
            support: component.support,
            alternatives,
        });
    }
    Ok(components)
}

fn capture_joint_post<I: MatchInput>(
    marginal: &GuardPresentation<'_, I>,
    guard: &[typed::guard::Literal],
    choices: &[(IdentityPort, Vec<Candidate>)],
    fixed: &mut Vec<(IdentityPort, Candidate)>,
    sparse: bool,
    capture: &mut impl FnMut(&GuardPresentation<'_, I>) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    let Some(((key, candidates), remaining)) = choices.split_first() else {
        return if fixed.is_empty() {
            capture(marginal)
        } else if let Some(joint) = guard_presentation(marginal.input, guard, fixed, sparse)? {
            capture(&joint)
        } else {
            Ok(())
        };
    };
    // Enumerate only identities read by this post, never the choices of an
    // independent support. The guard still checks the unobserved identities.
    for &candidate in candidates {
        fixed.push((*key, candidate));
        capture_joint_post(marginal, guard, remaining, fixed, sparse, capture)?;
        fixed.pop();
    }
    Ok(())
}

fn weaken_product_collisions(state: &BorrowState, components: &mut [impl PostAlternatives]) {
    if let [component] = components {
        for post in component.alternatives_mut() {
            post.weaken_collisions(state);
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
            post.weaken_collisions(state);
        }
        return;
    }

    let mut writes = Vec::new();
    for (index, component) in components.iter_mut().enumerate() {
        for post in component.alternatives_mut() {
            let start = writes.len();
            writes.extend(post.exact_write_footprints().map(|write| (index, write)));
            if post.has_duplicate_bindings() || has_write_collision(state, &writes[start..]) {
                post.weaken_writes();
                // Weakening family coverage can change the exact write footprints.
                writes.truncate(start);
                writes.extend(post.exact_write_footprints().map(|write| (index, write)));
            }
            writes.extend(post.suffix_write_footprints().map(|write| (index, write)));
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
    writes: &[(usize, super::super::super::facts::AccessFootprint)],
    compare: impl Fn(usize, usize) -> bool,
    mut collision: impl FnMut(usize, usize) -> bool,
) -> bool {
    use super::super::conflicts::{OperandAccessIndex, Overlap, overlap};
    let mut check = |left: usize, right: usize| {
        let (left_owner, left) = &writes[left];
        let (right_owner, right) = &writes[right];
        compare(*left_owner, *right_owner)
            && overlap(state, left, right) != Overlap::No
            && collision(*left_owner, *right_owner)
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
            .map(|(position, (_, access))| (position, access)),
    );
    writes.iter().enumerate().any(|(position, (_, access))| {
        index.any_later(state, position, access, |later| check(position, later))
    })
}

fn has_write_collision(
    state: &BorrowState,
    writes: &[(usize, super::super::super::facts::AccessFootprint)],
) -> bool {
    visit_write_collisions(state, writes, |_, _| true, |_, _| true)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Candidate {
    Wrapper(WrapperId),
    Cell(CellId),
    Allocation(AllocId),
}

pub(in crate::compiler_frontend::analysis::borrow_checker) struct GuardPresentation<'a, I> {
    input: &'a I,
    entries: FxHashMap<typed::PortId, EntryCapture>,
}

impl<I: MatchInput> GuardPresentation<'_, I> {
    /// A presentation can restrict existing storage, but cannot invent a
    /// binding or grant authority from an incomplete or family observation.
    pub(in crate::compiler_frontend::analysis::borrow_checker) fn exact_conditions(
        &self,
    ) -> Option<InlineVec<GuardCondition>> {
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
                && observed.kind == PayloadKind::Scalar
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

fn observed_candidates(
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

fn has_identity_choices(entry: &EntryCapture, kind: typed::guard::IdentityKind) -> bool {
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

type IdentityPort = (typed::guard::IdentityKind, typed::PortId);

fn guard_presentation<'a, I: MatchInput>(
    input: &'a I,
    path: &[typed::guard::Literal],
    fixed: &[(IdentityPort, Candidate)],
    sparse: bool,
) -> Result<Option<GuardPresentation<'a, I>>, InfrastructureFailure> {
    if path.is_empty() && fixed.is_empty() {
        return Ok(Some(GuardPresentation {
            input,
            entries: FxHashMap::default(),
        }));
    }
    use typed::guard::Predicate;
    let mut indices = FxHashMap::default();
    let mut domains = Vec::new();
    let mut equalities = Vec::new();
    let mut unequal = FxHashSet::default();
    for &(predicate, truth) in path {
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
            if let std::collections::hash_map::Entry::Vacant(index) = indices.entry(key) {
                let (values, complete) = observed_candidates(required(input.entry(key.1))?, key.0);
                let mut options: Vec<_> = values.into_iter().map(Some).collect();
                if !complete {
                    options.push(None);
                }
                index.insert(domains.len());
                domains.push((key, options));
            }
        }
        if truth {
            equalities.push((a, b));
        } else {
            unequal.insert((a.min(b), a.max(b)));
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
        let Some(cell) = capture.address.as_ref().and_then(AddressSet::definite) else {
            continue;
        };
        let address = Candidate::Cell(cell);
        if same_candidate(input.state(), address, address) != Some(true) {
            continue;
        }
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
    let compatible = |a: IdentityPort, left, b: IdentityPort, right| {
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
            // A covered peer is a feasibility witness, not a proof of the
            // missing route. Do not mint its storage or permissions.
            if sparse && candidates.contains(&None) {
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

fn required<T>(capture: Option<T>) -> Result<T, InfrastructureFailure> {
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

fn capture_typed_post(
    input: &impl MatchInput,
    post: &typed::Post,
) -> Result<CapturedPost, InfrastructureFailure> {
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
    for (cell, edit) in &post.cells {
        let address = resolve_writable_cell(input, cell)?;
        let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = edit;
        let mut value = CapturedValue::default();
        let mut roots = None;
        for alternative in values {
            if let Some(alternative) = alternative {
                let source = capture_typed_value(input, alternative)?;
                union_optional_roots(&mut roots, source.roots);
                merge_capture(&mut value, source.value);
            } else {
                value
                    .alternatives
                    .push(ValueAlt::plain(PayloadKind::Absent));
            }
        }
        let state = input.state();
        if matches!(cell, typed::CellPort::Terminal(_)) && state.has_dependency_carriers() {
            // Whole-place scalar writes keep lookup loans; projected writes replace
            // the old payload. A scalar entry witness is not a caller's lookup loan.
            for alternative in value
                .alternatives
                .iter_mut()
                .filter(|alternative| alternative.kind == PayloadKind::Scalar)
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
                            dependency
                                .entries
                                .as_slice()
                                .iter()
                                .any(|&id| state.entry_scalar_source(id).is_none())
                        })
                        .cloned(),
                );
                alternative.deps.sort_unstable();
                alternative.deps.dedup();
            }
        }
        canonicalise_capture(&mut value);
        let store = match edit {
            CellPost::Replace(_) => TypedStore::replace_cells(address, value),
            CellPost::WeakJoin(_) => TypedStore::write_cells(address, value),
        }
        .with_explicit_slot_payload();
        let store = if let Some(roots) = roots {
            store.with_slot_roots(roots)
        } else {
            store
        };
        let edit = match cell {
            typed::CellPort::Edge(holder, _) if holder.is_family() => {
                CapturedEdit::RouteCell(store)
            }
            _ => CapturedEdit::Cell(store),
        };
        capture.edits.push(edit);
    }
    for (family, edit) in &post.families {
        let holder = resolve_object(input, &family.receiver)?;
        let key = required(input.field(required(holder.ty)?, family.selector))?;
        let (receivers, coverage) = writable_holders(input, holder)?;
        let (FamilyPost::Extend(members) | FamilyPost::ReplaceAll(members)) = edit;
        let replace = match edit {
            FamilyPost::Extend(_) => Replacement::May,
            FamilyPost::ReplaceAll(_) => Replacement::Must,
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

fn capture_uncertainty(
    input: &impl MatchInput,
    clauses: &[typed::OpaqueClause],
) -> Result<CapturedUncertainty, InfrastructureFailure> {
    use typed::OpaqueDestination;
    let mut captured = CapturedUncertainty::default();
    for clause in clauses {
        let sources = capture_opaque_sources(input, &clause.sources)?;
        let links = clause
            .sources
            .links
            .iter()
            .map(|&port| required(input.entry(port)))
            .collect::<Result<InlineVec<_>, _>>()?;
        let mut reach = match &clause.destination {
            OpaqueDestination::Location(location) => {
                #[cfg(test)]
                if let Some(suffix) = input.uncertain_effects(clause) {
                    if !suffix.reaches.is_empty()
                        || !UncertainLocations::capture(input, location)?
                            .matches(input, &sources, &links, suffix)
                    {
                        return Err(unresolved_footprint_error());
                    }
                    captured.bindings.extend(suffix.bindings.iter().cloned());
                    captured.edits.extend(suffix.edits.iter().cloned());
                    captured.results.extend(suffix.results.iter().cloned());
                    continue;
                }
                capture_opaque_location(input, location, sources)?
            }
            OpaqueDestination::WritableReach(bound) => {
                #[cfg(test)]
                if input.uncertain_effects(clause).is_some() {
                    return Err(allocation_error(
                        "writable reach cannot accept pre-lowered writes",
                    ));
                }
                capture_writable_reach(input, bound, sources)?
            }
        };
        match &clause.destination {
            OpaqueDestination::Location(_) => {
                capture_reach_bindings(
                    input.state(),
                    &reach,
                    &links,
                    false,
                    &mut captured.bindings,
                )?;
                reach.roots.clear();
            }
            OpaqueDestination::WritableReach(bound)
                if bound.region == typed::ReachKind::EntryStructure =>
            {
                capture_reach_bindings(
                    input.state(),
                    &reach,
                    &links,
                    true,
                    &mut captured.bindings,
                )?;
            }
            OpaqueDestination::WritableReach(_) => {}
        }
        captured.reaches.push(reach);
    }
    Ok(captured)
}

fn capture_opaque_sources(
    input: &impl MatchInput,
    sources: &typed::OpaqueSources,
) -> Result<CapturedSources, InfrastructureFailure> {
    fn visit(
        input: &impl MatchInput,
        source: &typed::OpaqueSource,
        mut observe: impl FnMut(TypeId, &CapturedValue),
    ) -> Result<(), InfrastructureFailure> {
        match source {
            typed::OpaqueSource::Value(port) => {
                let entry = required(input.entry(*port))?;
                observe(required(entry.ty)?, &entry.value);
                Ok(())
            }
            typed::OpaqueSource::Reach(bound) => visit_bound_values(input, bound, observe),
        }
    }
    let mut captured = CapturedSources {
        dependencies: capture_dependencies(input, &sources.loans)?,
        ..Default::default()
    };
    for source in &sources.values {
        visit(input, source, |ty, value| {
            if !value.is_empty() {
                let entry = captured.values.entry(ty).or_default();
                merge_capture(entry, value.clone());
            }
        })?;
    }
    for value in captured.values.values_mut() {
        canonicalise_capture(value);
    }
    for carrier in &sources.dependencies {
        visit(input, carrier, |_, value| {
            captured.dependencies.extend(
                value
                    .alternatives
                    .iter()
                    .flat_map(|alt| alt.deps.iter().cloned()),
            );
        })?;
    }
    captured.dependencies.sort_unstable();
    captured.dependencies.dedup();
    Ok(captured)
}

fn unresolved_footprint_error() -> InfrastructureFailure {
    allocation_error("unresolved call effect exceeds its declared footprint")
}

#[derive(Default)]
#[cfg(test)]
struct UncertainLocations {
    bindings: FxHashMap<WrapperId, Option<TypeId>>,
    cells: FxHashMap<CellId, Option<TypeId>>,
    families: FxHashMap<(AllocId, FieldKey), Option<TypeId>>,
    results: FxHashMap<usize, Option<TypeId>>,
}

#[cfg(test)]
impl UncertainLocations {
    fn capture(
        input: &impl MatchInput,
        location: &typed::OutputPort,
    ) -> Result<Self, InfrastructureFailure> {
        use typed::OutputPort;
        let mut expected = Self::default();
        match location {
            OutputPort::Binding(wrapper) => {
                let wrapper = resolve_object(input, wrapper)?;
                if wrapper.writable == Some(false) {
                    return Err(unresolved_footprint_error());
                }
                expected.bindings.extend(
                    wrapper
                        .wrappers
                        .as_slice()
                        .iter()
                        .map(|&target| (target, wrapper.ty)),
                );
            }
            OutputPort::Cell(cell) => {
                let address = resolve_writable_cell(input, cell)?;
                if !cell_may_write(input, cell)? {
                    return Err(unresolved_footprint_error());
                }
                let ty = cell_value_type(input, cell)?;
                expected
                    .cells
                    .extend(address.cells().iter().map(|&cell| (cell, ty)));
            }
            OutputPort::Family(family) => {
                let receiver = resolve_object(input, &family.receiver)?;
                if receiver.writable == Some(false)
                    || !receiver.value.values.is_empty()
                        && receiver.value.values.iter().all(|value| !value.writable)
                {
                    return Err(unresolved_footprint_error());
                }
                let holder_type = required(receiver.ty)?;
                let field = required(input.field(holder_type, family.selector))?;
                expected.families.extend(
                    receiver
                        .value
                        .values
                        .iter()
                        .filter(|holder| holder.writable)
                        .map(|holder| {
                            let ty = input.field_value_type(holder_type, family.selector);
                            ((holder.id, field), ty)
                        }),
                );
            }
            OutputPort::Result(slot) => {
                expected.results.insert(*slot, input.result_type(*slot));
            }
        }
        Ok(expected)
    }

    fn matches(
        mut self,
        input: &impl MatchInput,
        sources: &CapturedSources,
        links: &[&EntryCapture],
        capture: &CapturedUncertainty,
    ) -> bool {
        // Consume each declared location once so missing and duplicate edits both fail.
        let bindings_match = capture.bindings.iter().all(|binding| {
            self.bindings.remove(&binding.target).is_some_and(|ty| {
                suffix_binding_matches(input.state(), links, &sources.dependencies, ty, binding)
            })
        });
        if !bindings_match {
            return false;
        }
        let edits_match = capture.edits.iter().all(|edit| match edit {
            CapturedEdit::Cell(store) => store
                .captured_address()
                .map(AddressSet::cells)
                .zip(store.captured_value())
                .is_some_and(|(targets, value)| {
                    targets.iter().all(|cell| {
                        self.cells
                            .remove(cell)
                            .is_some_and(|ty| suffix_value_matches(input, sources, ty, value))
                    })
                }),
            CapturedEdit::Family {
                receivers,
                key,
                members,
                ..
            } => {
                !members.is_empty()
                    && receivers.iter().all(|holder| {
                        self.families.remove(&(*holder, *key)).is_some_and(|ty| {
                            members.iter().all(|member| {
                                suffix_value_matches(input, sources, ty, &member.value)
                            })
                        })
                    })
            }
            CapturedEdit::RouteCell(_) | CapturedEdit::RouteFamily { .. } => false,
        });
        if !edits_match {
            return false;
        }
        capture.results.iter().all(|(slot, value)| {
            self.results
                .remove(slot)
                .is_some_and(|ty| suffix_value_matches(input, sources, ty, value))
        }) && self.bindings.is_empty()
            && self.cells.is_empty()
            && self.families.is_empty()
            && self.results.is_empty()
    }
}

fn cell_value_type(
    input: &impl MatchInput,
    cell: &typed::CellPort,
) -> Result<Option<TypeId>, InfrastructureFailure> {
    Ok(match cell {
        typed::CellPort::Slot(wrapper) => resolve_object(input, wrapper)?.ty,
        typed::CellPort::Terminal(port) => required(input.entry(*port))?.ty,
        typed::CellPort::Edge(holder, selector) => {
            input.field_value_type(required(resolve_object(input, holder)?.ty)?, *selector)
        }
    })
}

#[cfg(test)]
fn suffix_value_matches(
    input: &impl MatchInput,
    sources: &CapturedSources,
    ty: Option<TypeId>,
    value: &CapturedValue,
) -> bool {
    let certified = ty.and_then(|ty| sources.values.get(&ty));
    let allocation = ty
        .and_then(|ty| input.reach_layout()?.types.get(&ty))
        .map(|descriptor| descriptor.allocation);
    let permitted = |value: &StoredValue| {
        allocation != Some(false)
            && certified.is_some_and(|source| {
                source.values.iter().any(|candidate| {
                    candidate.id == value.id && (!value.writable || candidate.writable)
                })
            })
    };
    !value.is_empty()
        && value.values.iter().all(permitted)
        && value
            .views
            .iter()
            .all(|id| certified.is_some_and(|source| source.views.contains(id)))
        && value.alternatives.iter().all(|alt| {
            let mut own = certified
                .into_iter()
                .flat_map(|source| &source.alternatives)
                .filter(|known| match (known.kind, alt.kind) {
                    (PayloadKind::Allocation(a), PayloadKind::Allocation(b)) => {
                        a.id == b.id && (!b.writable || a.writable)
                    }
                    (a, b) => a == b,
                });
            alt.deps.iter().all(|dep| {
                sources.dependencies.contains(dep)
                    || own.clone().any(|source| source.deps.contains(dep))
            }) && match alt.kind {
                PayloadKind::Allocation(value) => permitted(&value),
                PayloadKind::Scalar => allocation != Some(true),
                PayloadKind::Unknown => own.next().is_some(),
                PayloadKind::Absent => true,
            }
        })
}

fn cell_may_write(
    input: &impl MatchInput,
    cell: &typed::CellPort,
) -> Result<bool, InfrastructureFailure> {
    Ok(match cell {
        typed::CellPort::Terminal(port) => required(input.entry(*port))?.writable != Some(false),
        typed::CellPort::Slot(wrapper) => resolve_object(input, wrapper)?.writable != Some(false),
        typed::CellPort::Edge(holder, _) => {
            let holder = resolve_object(input, holder)?;
            holder.writable != Some(false)
                && (holder.value.values.is_empty()
                    || holder.value.values.iter().any(|value| value.writable))
        }
    })
}
fn writable_holders(
    input: &impl MatchInput,
    entry: &EntryCapture,
) -> Result<(Vec<AllocId>, Coverage), InfrastructureFailure> {
    let coverage = entry.allocation_coverage.unwrap_or(Coverage::Partial);
    if entry.writable == Some(false) {
        return Ok((Vec::new(), coverage));
    }
    let mut holders: Vec<_> = entry
        .value
        .values
        .iter()
        .filter(|value| value.writable)
        .map(|value| value.id)
        .collect();
    if entry.value.values.is_empty() {
        holders.extend_from_slice(&entry.value.views);
        if holders.is_empty()
            && coverage == Coverage::Partial
            && let Some(address) = &entry.address
        {
            let captured =
                capture_graph_values(input.state().resolve_captured_allocs(address, None));
            holders.extend(
                captured
                    .values
                    .into_iter()
                    .filter_map(|value| value.writable.then_some(value.id)),
            );
            holders.extend(captured.views);
        }
        if holders.is_empty() && coverage == Coverage::Partial {
            return Err(unresolved_footprint_error());
        }
    }
    holders.sort_unstable();
    holders.dedup();
    Ok((holders, coverage))
}

fn resolve_writable_cell(
    input: &impl MatchInput,
    cell: &typed::CellPort,
) -> Result<AddressSet, InfrastructureFailure> {
    if let typed::CellPort::Edge(holder, selector) = cell {
        let entry = resolve_object(input, holder)?;
        let field = required(input.field(required(entry.ty)?, *selector))?;
        let (holders, coverage) = writable_holders(input, entry)?;
        let exact = matches!(&holders[..], [holder] if input.state().alloc_singular(*holder))
            && entry.value.values.iter().all(|value| value.writable);
        let address = AddressSet::from_cells(
            holders.into_iter().map(|id| CellId::Projected(id, field)),
            coverage,
        );
        return Ok(if exact {
            address.with_singleton_proof()
        } else {
            address
        });
    }
    let (address, _) = resolve_cell(input, cell)?;
    if address.cells().is_empty()
        && address.may_coverage() == Coverage::Partial
        && cell_may_write(input, cell)?
    {
        return Err(unresolved_footprint_error());
    }
    Ok(address)
}

#[cfg(test)]
fn suffix_binding_matches(
    state: &BorrowState,
    links: &[&EntryCapture],
    dependencies: &[ReceiverDependency],
    ty: Option<TypeId>,
    binding: &CapturedBinding,
) -> bool {
    let compatible = |test: &dyn Fn(&EntryCapture) -> bool| {
        links.iter().any(|source| {
            ty.is_some() && source.ty == ty && binding.roots == source.roots && test(source)
        })
    };
    let edit = &binding.update;
    match edit {
        BindingEdit::Slot => binding.roots.is_none(),
        BindingEdit::Link {
            targets,
            writable,
            routes,
            origin,
            coverage,
        } => {
            !*writable
                && !targets.as_slice().is_empty()
                && targets.as_slice().iter().all(|target| {
                    compatible(&|source| {
                        !source.cell_only
                            && source.wrappers.as_slice().contains(target)
                            && (*coverage == Coverage::Partial
                                || source.wrapper_coverage == Some(Coverage::Complete))
                            && *routes == opaque_link_routes(source, dependencies)
                            && origin.is_none_or(|origin| source.origin == Some(origin))
                    })
                })
        }
        BindingEdit::Projected {
            addresses,
            writable,
            origin,
        } => {
            !*writable
                && !addresses.cells().is_empty()
                && addresses
                    .cells()
                    .iter()
                    .all(|cell| matches!(cell, CellId::Projected(..)))
                && compatible(&|source| {
                    opaque_projected_link(state, source, dependencies).as_ref() == Some(addresses)
                        && origin.is_none_or(|origin| source.origin == Some(origin))
                })
        }
    }
}

fn capture_opaque_location(
    input: &impl MatchInput,
    location: &typed::OutputPort,
    sources: CapturedSources,
) -> Result<CapturedReach, InfrastructureFailure> {
    let layout = required(input.reach_layout())?.clone();
    let mut reach = CapturedReach {
        destination: typed::OpaqueDestination::Location(location.clone()),
        sources,
        layout,
        roots: Vec::new(),
        locations: Vec::new(),
        results: Vec::new(),
    };
    use typed::{CellPort, OutputPort};
    match location {
        OutputPort::Binding(object) => {
            let root = resolve_object(input, object)?;
            if root.writable == Some(false) {
                return Err(allocation_error("bounded binding target is read-only"));
            }
            required(reach.layout.types.get(&required(root.ty)?))?;
            reach.roots.push(root.clone());
        }
        OutputPort::Cell(cell) => {
            if !cell_may_write(input, cell)? {
                return Err(allocation_error("bounded cell target is read-only"));
            }
            let ty = required(cell_value_type(input, cell)?)?;
            required(reach.layout.types.get(&ty))?;
            let address = resolve_writable_cell(input, cell)?;
            reach.locations.push((ty, address));
        }
        OutputPort::Family(family) => {
            let cell = CellPort::Edge(family.receiver.clone(), family.selector);
            if !cell_may_write(input, &cell)? {
                return Err(allocation_error("bounded family target is read-only"));
            }
            let receiver = resolve_object(input, &family.receiver)?;
            let ty = required(input.field_value_type(required(receiver.ty)?, family.selector))?;
            required(reach.layout.types.get(&ty))?;
            reach
                .locations
                .push((ty, resolve_writable_cell(input, &cell)?));
        }
        OutputPort::Result(slot) => {
            let ty = required(input.result_type(*slot))?;
            required(reach.layout.types.get(&ty))?;
            reach.results.push((*slot, ty));
        }
    }
    Ok(reach)
}

fn capture_writable_reach(
    input: &impl MatchInput,
    bound: &typed::ReachBound,
    sources: CapturedSources,
) -> Result<CapturedReach, InfrastructureFailure> {
    let layout = required(input.reach_layout())?.clone();
    if layout.types.values().any(|descriptor| {
        descriptor
            .children
            .iter()
            .any(|&(_, ty)| !layout.types.contains_key(&ty))
    }) {
        return Err(allocation_error(
            "writable reach layout is missing a child endpoint",
        ));
    }
    let mut roots = Vec::with_capacity(bound.roots.len());
    let mut types = FxHashSet::default();
    let mut pending = Vec::new();
    for &root in &bound.roots {
        let entry = required(input.entry(root))?;
        let ty = required(entry.ty)?;
        let descriptor = required(layout.types.get(&ty))?;
        let cell = entry.address.as_ref();
        if entry.writable == Some(false)
            || bound.region == typed::ReachKind::Cell && cell.is_none()
            || bound.region == typed::ReachKind::Referent && !descriptor.allocation
        {
            return Err(allocation_error(
                "writable reach has no permitted typed root",
            ));
        }
        pending.push(ty);
        roots.push(entry.clone());
    }
    while let Some(ty) = pending.pop() {
        if types.insert(ty) {
            let descriptor = required(layout.types.get(&ty))?;
            if bound.region != typed::ReachKind::Cell {
                pending.extend(descriptor.children.iter().map(|&(_, child)| child));
            }
        }
    }
    if bound.types.iter().any(|expected| {
        !types
            .iter()
            .any(|ty| layout.types[ty].identity.as_ref() == Some(expected))
    }) {
        return Err(allocation_error(
            "writable reach contains a type outside its root layout",
        ));
    }
    Ok(CapturedReach {
        destination: typed::OpaqueDestination::WritableReach(bound.clone()),
        layout,
        roots,
        sources,
        locations: Vec::new(),
        results: Vec::new(),
    })
}

fn opaque_link_routes(
    source: &EntryCapture,
    dependencies: &[ReceiverDependency],
) -> Option<AddressSet> {
    let mut routes = source.address.clone().or_else(|| {
        (!dependencies.is_empty()).then(|| {
            AddressSet::from_cells(
                source.wrappers.as_slice().iter().copied().map(CellId::Slot),
                source.wrapper_coverage.unwrap_or(Coverage::Partial),
            )
        })
    })?;
    routes.add_retained_dependencies(dependencies);
    Some(routes)
}

fn opaque_projected_link(
    state: &BorrowState,
    source: &EntryCapture,
    dependencies: &[ReceiverDependency],
) -> Option<AddressSet> {
    if !source.cell_only
        && source.wrapper_coverage == Some(Coverage::Complete)
        && !source.wrappers.as_slice().is_empty()
    {
        return None;
    }
    let address = source.address.as_ref()?;
    let mut cells = address
        .cells()
        .iter()
        .copied()
        .filter(|cell| matches!(cell, CellId::Projected(..)))
        .peekable();
    cells.peek()?;
    let mut projected = address.clone();
    if address
        .cells()
        .iter()
        .any(|cell| matches!(cell, CellId::Slot(_)))
    {
        projected.restrict_cells(cells, address.coverage == Coverage::Complete, state);
    }
    projected.add_retained_dependencies(dependencies);
    Some(projected)
}

fn capture_reach_bindings(
    state: &BorrowState,
    reach: &CapturedReach,
    links: &[&EntryCapture],
    restrict_types: bool,
    edits: &mut Vec<CapturedBinding>,
) -> Result<(), InfrastructureFailure> {
    for root in &reach.roots {
        let ty = required(root.ty)?;
        if root.cell_only
            || root.wrappers.as_slice().is_empty()
            || restrict_types
                && !reach.layout.types[&ty]
                    .identity
                    .as_ref()
                    .is_some_and(|identity| {
                        reach
                            .bound()
                            .is_some_and(|bound| bound.types.binary_search(identity).is_ok())
                    })
        {
            continue;
        }
        for &target in root.wrappers.as_slice() {
            let edit = |update, roots| CapturedBinding {
                target,
                update,
                roots,
                replace: Replacement::May,
            };
            edits.push(edit(BindingEdit::Slot, None));
            for source in links {
                if source.ty != Some(ty) {
                    continue;
                }
                let targets = if source.cell_only {
                    SmallSet::Empty
                } else {
                    SmallSet::from_iter(
                        source
                            .wrappers
                            .as_slice()
                            .iter()
                            .copied()
                            .filter(|&wrapper| wrapper != target),
                    )
                };
                if !targets.as_slice().is_empty() {
                    edits.push(edit(
                        BindingEdit::Link {
                            targets,
                            writable: false,
                            coverage: source.wrapper_coverage.unwrap_or(Coverage::Partial),
                            origin: source.origin,
                            routes: opaque_link_routes(source, &reach.sources.dependencies),
                        },
                        source.roots.clone(),
                    ));
                }
                if let Some(addresses) =
                    opaque_projected_link(state, source, &reach.sources.dependencies)
                {
                    edits.push(edit(
                        BindingEdit::Projected {
                            addresses,
                            writable: false,
                            origin: source.origin,
                        },
                        source.roots.clone(),
                    ));
                }
            }
        }
    }
    Ok(())
}

fn visit_typed_values(
    state: &BorrowState,
    layout: &ReachLayout,
    mutable: &[bool],
    roots: Vec<(TypeId, CapturedValue)>,
    deep: bool,
    mut visit: impl FnMut(TypeId, &CapturedValue),
) {
    let mut pending: Vec<_> = roots
        .into_iter()
        .map(|(ty, value)| (ty, value, Vec::new()))
        .collect();
    let mut seen = FxHashSet::default();
    while let Some((ty, mut value, mut ancestry)) = pending.pop() {
        visit(ty, &value);
        if !deep {
            continue;
        }
        value.values.retain(|stored| seen.insert((ty, *stored)));
        if value.values.is_empty() {
            continue;
        }
        let Some(descriptor) = layout.types.get(&ty) else {
            continue;
        };
        let recursive = ancestry.contains(&ty);
        if !recursive {
            ancestry.push(ty);
        }
        for &(key, child) in &descriptor.children {
            let Some(endpoint) = layout.types.get(&child) else {
                continue;
            };
            let filtered;
            let capture = if recursive {
                filtered = CapturedValue::new(
                    value
                        .values
                        .iter()
                        .copied()
                        .filter(|value| state.alloc_group_is_explicit(value.id, key))
                        .collect(),
                    Vec::new(),
                );
                if filtered.values.is_empty() {
                    continue;
                }
                &filtered
            } else {
                &value
            };
            let mut graph = ResolvedPlace::from_capture(capture);
            if endpoint.allocation {
                // Preserve the observed source permissions while collecting possible values.
                state.step_resolved(&mut graph, key, mutable);
                pending.push((child, capture_graph_values(graph), ancestry.clone()));
            } else {
                let scalar = state.capture_scalar_projection(&graph, key);
                visit(child, &scalar);
            }
        }
    }
}

fn visit_bound_values(
    input: &impl MatchInput,
    bound: &typed::ReachBound,
    mut visit: impl FnMut(TypeId, &CapturedValue),
) -> Result<(), InfrastructureFailure> {
    let layout = required(input.reach_layout())?;
    let roots = bound
        .roots
        .iter()
        .map(|&port| {
            let entry = required(input.entry(port))?;
            let ty = required(entry.ty)?;
            required(layout.types.get(&ty))?;
            Ok((ty, entry.value.clone()))
        })
        .collect::<Result<_, InfrastructureFailure>>()?;
    visit_typed_values(
        input.state(),
        layout,
        input.local_mutable(),
        roots,
        bound.region != typed::ReachKind::Cell,
        |ty, value| {
            if layout.types[&ty]
                .identity
                .as_ref()
                .is_some_and(|identity| bound.types.binary_search(identity).is_ok())
            {
                visit(ty, value);
            }
        },
    );
    Ok(())
}

impl CapturedReach {
    fn bound(&self) -> Option<&typed::ReachBound> {
        match &self.destination {
            typed::OpaqueDestination::WritableReach(bound) => Some(bound),
            typed::OpaqueDestination::Location(_) => None,
        }
    }

    fn region(&self) -> typed::ReachKind {
        self.bound()
            .map_or(typed::ReachKind::Cell, |bound| bound.region)
    }

    fn writable_targets(
        &self,
        state: &BorrowState,
        mutable: &[bool],
    ) -> Result<FxHashMap<TypeId, Vec<CellId>>, InfrastructureFailure> {
        let includes = |ty| {
            self.layout.types[&ty]
                .identity
                .as_ref()
                .is_some_and(|identity| {
                    self.bound()
                        .is_some_and(|bound| bound.types.binary_search(identity).is_ok())
                })
        };
        let mut targets = FxHashMap::<TypeId, Vec<CellId>>::default();
        for (ty, address) in &self.locations {
            targets
                .entry(*ty)
                .or_default()
                .extend_from_slice(address.cells());
        }
        let mut pending = Vec::new();
        for root in &self.roots {
            let ty = root.ty.unwrap();
            if self.region() != typed::ReachKind::Referent
                && includes(ty)
                && let Some(address) = &root.address
            {
                if address.cells().is_empty() && address.may_coverage() == Coverage::Partial {
                    return Err(allocation_error(
                        "bounded writable reach has an unknown target cell",
                    ));
                }
                targets
                    .entry(ty)
                    .or_default()
                    .extend_from_slice(address.cells());
            }
            if self.region() != typed::ReachKind::Cell && self.layout.types[&ty].allocation {
                let mut value = if self.region() == typed::ReachKind::EntryStructure
                    && let Some(address) = &root.address
                {
                    let mut resolved = state.resolve_captured_allocs(address, None);
                    state.mark_alloc_provenance_readonly(mutable, &mut resolved);
                    capture_graph_values(resolved)
                } else {
                    root.value.clone()
                };
                if value.values.is_empty() {
                    value
                        .values
                        .extend(value.views.iter().map(|&id| StoredValue {
                            id,
                            writable: root.writable != Some(false),
                        }));
                }
                pending.push((ty, value, Vec::new()));
            }
        }
        let mut visited = FxHashSet::default();
        while let Some((ty, capture, mut ancestry)) = pending.pop() {
            if capture.values.is_empty()
                && capture.views.is_empty()
                && capture
                    .alternatives
                    .iter()
                    .any(|alt| alt.kind == PayloadKind::Unknown)
                && Self::has_bounded_descendant(&self.layout.types, ty, includes)
            {
                // A fresh ID would not describe which existing allocation the
                // unknown value may alias. Refuse rather than preserve by omission.
                return Err(allocation_error(
                    "bounded writable reach has an unknown target allocation",
                ));
            }
            let recursive = ancestry.contains(&ty);
            if !recursive {
                ancestry.push(ty);
            }
            for stored in capture.values.into_iter().filter(|value| value.writable) {
                if !visited.insert((ty, stored.id)) {
                    continue;
                }
                for &(key, child) in &self.layout.types[&ty].children {
                    if includes(child) {
                        targets
                            .entry(child)
                            .or_default()
                            .push(CellId::Projected(stored.id, key));
                    }
                    if self.layout.types[&child].allocation
                        && (!recursive || state.alloc_group_is_explicit(stored.id, key))
                    {
                        let mut graph = ResolvedPlace::from_values(&[stored], Vec::new());
                        step_graph(state, mutable, &mut graph, key);
                        pending.push((child, capture_graph_values(graph), ancestry.clone()));
                    }
                }
            }
        }
        Ok(targets)
    }

    fn apply(
        self,
        targets: FxHashMap<TypeId, Vec<CellId>>,
        state: &mut BorrowState,
        order: OrderKey,
    ) -> (PublicationCarriers, Vec<(usize, CapturedValue)>) {
        let mut built = FxHashSet::default();

        let mut receipt = PublicationCarriers::default();
        let mut targets: Vec<_> = targets.into_iter().collect();
        targets.sort_unstable_by_key(|(ty, _)| *ty);
        for (ty, mut cells) in targets {
            if cells.is_empty() {
                continue;
            }
            cells.sort_unstable();
            cells.dedup();
            let value = self.opaque_value(&mut built, state, order, ty, &mut receipt);
            for selector in [FieldKey::Elem, FieldKey::MapKey] {
                let holders: Vec<_> = cells
                    .extract_if(.., |cell| {
                        matches!(cell,
                            CellId::Projected(_, key) if *key == selector
                        )
                    })
                    .map(|cell| match cell {
                        CellId::Projected(holder, _) => holder,
                        _ => unreachable!(),
                    })
                    .collect();
                if !holders.is_empty() {
                    let mut member = value.clone();
                    member
                        .alternatives
                        .push(ValueAlt::plain(PayloadKind::Absent));
                    if self.initialises_retained_family() {
                        receipt.append(state.publish_route_family_initialisation(
                            &holders,
                            selector,
                            &[FamilyMember {
                                value: member,
                                at_most_once: false,
                            }],
                        ));
                        continue;
                    }
                    receipt.append(state.publish_family_members(
                        &holders,
                        Coverage::Partial,
                        selector,
                        Replacement::May,
                        &[FamilyMember {
                            value: member,
                            at_most_once: false,
                        }],
                    ));
                    receipt.append(state.publish_family_members(
                        &holders,
                        Coverage::Partial,
                        selector,
                        Replacement::Must,
                        &[],
                    ));
                }
            }
            if !cells.is_empty() {
                let write = TypedStore::write_cells(
                    AddressSet::from_cells(cells, Coverage::Partial),
                    value,
                )
                .with_explicit_slot_payload();
                receipt.append(if self.initialises_retained_family() {
                    state.publish_route_initialisation(&write)
                } else {
                    state.publish_store(&write)
                });
            }
        }
        let results = self
            .results
            .iter()
            .map(|&(slot, ty)| {
                let mut value = self.opaque_value(&mut built, state, order, ty, &mut receipt);
                if self.layout.types[&ty].allocation && value.values.len() > 1 {
                    // A loaded opaque result is one occurrence even when its
                    // predecessor may supply any of several allocations.
                    let view = state.call_view_id(order, self.layout.error, slot as u32);
                    for member in &value.values {
                        state.add_view_member(view, member.id);
                    }
                    value.views.push(view);
                }
                (slot, value)
            })
            .collect();
        (receipt, results)
    }

    fn initialises_retained_family(&self) -> bool {
        use typed::{CellPort, OpaqueDestination, OutputPort};
        match &self.destination {
            OpaqueDestination::Location(OutputPort::Cell(CellPort::Edge(holder, _))) => {
                holder.is_family()
            }
            OpaqueDestination::Location(OutputPort::Family(family)) => family.receiver.is_family(),
            _ => false,
        }
    }

    fn has_bounded_descendant(
        types: &ReachTypes,
        root: TypeId,
        includes: impl Fn(TypeId) -> bool,
    ) -> bool {
        let mut pending = vec![root];
        let mut visited = FxHashSet::default();
        while let Some(ty) = pending.pop() {
            if !visited.insert(ty) {
                continue;
            }
            for &(_, child) in &types[&ty].children {
                if includes(child) {
                    return true;
                }
                if types[&child].allocation {
                    pending.push(child);
                }
            }
        }
        false
    }

    fn opaque_value(
        &self,
        built: &mut FxHashSet<TypeId>,
        state: &mut BorrowState,
        order: OrderKey,
        ty: TypeId,
        receipt: &mut PublicationCarriers,
    ) -> CapturedValue {
        let descriptor = &self.layout.types[&ty];
        let mut value = self.sources.values.get(&ty).cloned().unwrap_or_default();
        if descriptor.allocation {
            let fresh = state.opaque_route_id(order, self.layout.error, &self.destination, ty.0);
            let fresh = StoredValue {
                id: fresh,
                writable: true,
            };
            value
                .alternatives
                .retain(|alt| alt.kind != PayloadKind::Absent);
            merge_capture(&mut value, CapturedValue::new(vec![fresh], Vec::new()));
            if built.insert(ty) {
                for &(key, child) in &descriptor.children {
                    let child = self.opaque_value(built, state, order, child, receipt);
                    if matches!(key, FieldKey::Elem | FieldKey::MapKey) {
                        receipt.append(state.publish_route_family_initialisation(
                            &[fresh.id],
                            key,
                            &[FamilyMember {
                                value: child,
                                at_most_once: false,
                            }],
                        ));
                    } else {
                        receipt.append(state.publish_route_initialisation(
                            &TypedStore::write_cells(
                                AddressSet::from_cells(
                                    [CellId::Projected(fresh.id, key)],
                                    Coverage::Partial,
                                ),
                                child,
                            ),
                        ));
                    }
                }
            }
        } else {
            // A certified opaque scalar may be independently computed. Its
            // captured alternatives already name the possible predecessor
            // values; an unqualified Unknown would reopen that source bound
            // when the caller publishes its own summary.
            value
                .alternatives
                .push(ValueAlt::plain(PayloadKind::Scalar));
        }
        if !self.sources.dependencies.is_empty() {
            for alternative in &mut value.alternatives {
                alternative
                    .deps
                    .extend_from_slice(&self.sources.dependencies);
                alternative.deps.sort_unstable();
                alternative.deps.dedup();
            }
        }
        canonicalise_capture(&mut value);
        value
    }
}

fn resolve_object<'a>(
    input: &'a impl MatchInput,
    object: &typed::ObjectRef,
) -> Result<&'a EntryCapture, InfrastructureFailure> {
    required(match object {
        typed::ObjectRef::Entry(port) => input.entry(*port),
        _ => input.retained(object),
    })
}

fn resolve_cell(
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

fn capture_derivation(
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

fn capture_dependencies(
    input: &impl MatchInput,
    dependencies: &[typed::ReceiverDependency],
) -> Result<DependencySet, InfrastructureFailure> {
    let mut lowered = Vec::with_capacity(dependencies.len());
    for dependency in dependencies {
        let mut coverage = Coverage::Complete;
        let mut receivers = Vec::new();
        match dependency {
            typed::ReceiverDependency::Known(objects) => {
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
        }
        lowered.push(ReceiverDependency {
            entries: SmallSet::from_iter(receivers),
            coverage,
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

fn merge_capture(target: &mut CapturedValue, mut source: CapturedValue) {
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
    target.views.extend(source.views);
}

fn canonicalise_capture(value: &mut CapturedValue) {
    value.values.sort_unstable();
    value.values.dedup();
    value.views.sort_unstable();
    value.views.dedup();
    value.alternatives.sort_unstable();
    value.alternatives.dedup();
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

    fn apply(self, state: &mut BorrowState, possible: bool) -> PublicationCarriers {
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
        state.publish_captured_binding(
            self.target,
            alts,
            coverage,
            routes,
            if possible {
                Replacement::May
            } else {
                self.replace
            },
            self.roots,
        )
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
        matches!(self, Self::Cell(store) if wrapper.age == WrapperAge::Current && store.captures_slot(wrapper.local))
    }

    fn remap(&mut self, state: &BorrowState, retirement: AllocationRetirement) {
        match self {
            Self::Cell(store) | Self::RouteCell(store) => store.remap(state, retirement),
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
            Self::RouteCell(store) => state.publish_route_initialisation(store),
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
    fn exact_write_footprints(
        &self,
    ) -> impl Iterator<Item = super::super::super::facts::AccessFootprint> + '_ {
        Self::edit_footprints(&self.edits)
    }

    fn edit_footprints(
        edits: &[CapturedEdit],
    ) -> impl Iterator<Item = super::super::super::facts::AccessFootprint> + '_ {
        use super::super::super::facts::{AccessFootprint, PlaceUse};
        edits.iter().filter_map(|edit| {
            let address = match edit {
                CapturedEdit::Cell(store) => store.captured_address()?.clone(),
                CapturedEdit::Family {
                    receivers,
                    key,
                    coverage,
                    ..
                } => AddressSet::from_cells(
                    receivers
                        .iter()
                        .map(|&holder| CellId::Projected(holder, *key)),
                    *coverage,
                ),
                CapturedEdit::RouteCell(_) | CapturedEdit::RouteFamily { .. } => return None,
            };
            Some(AccessFootprint::cells(address, PlaceUse::Replace))
        })
    }

    fn suffix_write_footprints(
        &self,
    ) -> impl Iterator<Item = super::super::super::facts::AccessFootprint> + '_ {
        use super::super::super::facts::{AccessFootprint, PlaceUse};
        let suffix = self.uncertainty.as_ref();
        let edits = suffix
            .into_iter()
            .flat_map(|suffix| Self::edit_footprints(&suffix.edits));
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
                    .locations
                    .iter()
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
                        CapturedEdit::Cell(store) | CapturedEdit::RouteCell(store) => {
                            (store.captured_value(), &[][..])
                        }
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
        edits
            .chain(reach)
            .chain(direct_suffix)
            .chain(prefix_reachable)
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn weaken_collisions(
        &mut self,
        state: &BorrowState,
    ) {
        if self.has_collisions(state) {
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

    fn has_collisions(&self, state: &BorrowState) -> bool {
        if self.has_duplicate_bindings() {
            return true;
        }
        if self.edits.len() < 2 {
            return false;
        }
        let writes: InlineVec<_> = self
            .exact_write_footprints()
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
                CapturedEdit::Family {
                    coverage, members, ..
                } => {
                    *coverage = Coverage::Partial;
                    for member in members {
                        member.at_most_once = false;
                    }
                }
                CapturedEdit::RouteCell(_) | CapturedEdit::RouteFamily { .. } => {}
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
            result.roots.as_ref().is_some_and(|roots| roots.contains(local))
                || result.value.names_allocation(&names)
        }) || self.edits.iter().any(|edit| {
            matches!(edit, CapturedEdit::Cell(store) if store.captures_current(local, &names))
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
                        reach.roots.iter().any(|root| {
                            root.wrappers.as_slice().contains(&wrapper)
                                || root.address.as_ref().is_some_and(|address| {
                                    address.cells().contains(&CellId::Slot(wrapper))
                                })
                        }) || reach
                            .locations
                            .iter()
                            .any(|(_, address)| address.cells().contains(&CellId::Slot(wrapper)))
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
            for (_, value) in &mut unknown.results {
                value.remap(state, retirement);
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
                for (_, address) in &mut reach.locations {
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
            receipt.append(edit.into_owned().apply(state, false));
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
                receipt.append(edit.into_owned().apply(state, true));
            }
            for edit in capture_rows(edits) {
                receipt.append(CapturedEdit::apply(edit, state, true));
            }
            for (reach, targets) in capture_rows(reaches).zip(targets) {
                let (suffix_receipt, bounded_results) =
                    reach.into_owned().apply(targets, state, order);
                receipt.append(suffix_receipt);
                suffix_results.extend(bounded_results);
            }
            for (slot, value) in suffix_results {
                if let Some(result) = results.iter_mut().find(|result| result.slot == slot) {
                    merge_capture(&mut result.value, value);
                    canonicalise_capture(&mut result.value);
                    result.derivation = None;
                } else {
                    results.push(CapturedResult {
                        slot,
                        value,
                        roots: None,
                        explicit_slot_payload: true,
                        derivation: None,
                    });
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

fn union_optional_roots(target: &mut Option<RootSet>, source: Option<RootSet>) {
    if let Some(source) = source {
        match target {
            Some(target) => {
                target.union_with(&source);
            }
            None => *target = Some(source),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum CallLane<'a> {
    Lookup,
    External(&'a [ExternalReturnSlot]),
    Opaque(Inputs<'a>),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Inputs<'a> {
    Fresh,
    Args(&'a [usize]),
    Any,
}

impl<'a> CallLane<'a> {
    pub(super) fn new(returns: CallReturns<'a>, lane: InvokeLane) -> Self {
        match (returns, lane) {
            (CallReturns::External(slots), InvokeLane::Success) => Self::External(slots),
            (CallReturns::External(_), InvokeLane::Error) => Self::Opaque(Inputs::Any),
            (CallReturns::Fresh, _) => Self::Opaque(Inputs::Fresh),
            (CallReturns::Summary(_), _) => unreachable!("source calls use typed continuations"),
        }
    }

    fn opaque_inputs(self, slot: usize) -> Inputs<'a> {
        match self {
            Self::Opaque(inputs) => inputs,
            Self::External(slots) => match slots.get(slot).map(|slot| &slot.alias) {
                Some(ExternalReturnAlias::AliasArgs(indices)) => Inputs::Args(indices),
                Some(ExternalReturnAlias::Fresh) => Inputs::Fresh,
                None => Inputs::Any,
            },
            Self::Lookup => unreachable!("lookups capture their member directly"),
        }
    }

    pub(super) fn retains_result(self) -> bool {
        match self {
            Self::Opaque(Inputs::Fresh) => false,
            Self::Lookup => true,
            Self::External(slots) => slots.iter().any(|slot| {
                matches!(&slot.alias, ExternalReturnAlias::AliasArgs(indices) if !indices.is_empty())
            }),
            Self::Opaque(_) => true,
        }
    }

    pub(super) fn may_retain(self, argument: usize, roots: &[RootSet]) -> bool {
        match self {
            Self::Lookup => argument == 0,
            Self::External(slots) => slots.iter().any(|slot| {
                matches!(&slot.alias, ExternalReturnAlias::AliasArgs(indices) if indices.contains(&argument))
            }),
            Self::Opaque(Inputs::Args(indices)) => indices.contains(&argument),
            Self::Opaque(Inputs::Any) => roots.get(argument).is_some_and(|root| !root.is_empty()),
            Self::Opaque(Inputs::Fresh) => false,
        }
    }
}

pub(super) fn capture_native_post(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actuals: &mut CallActuals<'_>,
    results: impl Iterator<Item = HirLocalDestination> + Clone,
    lane: CallLane<'_>,
    outcome: InvokeLane,
    arg_value_roots: &[RootSet],
) -> Result<CapturedPost, BorrowCheckError> {
    let mut post = CapturedPost::default();
    let mut opaque = FxHashMap::default();
    let multiple = results.clone().nth(1).is_some();
    for (slot, dest) in results.enumerate() {
        let mut value = CapturedValue::default();
        let inputs = lane.opaque_inputs(slot);
        if let Some(ty) = result_type(input, dest)? {
            let opaque = opaque_inputs(&mut opaque, input, actuals, inputs)?;
            let mut values = opaque.values(ty);
            if opaque.has_inputs()
                || multiple
                || matches!(dest, HirLocalDestination::Update(_))
                || !heap_children(input.context, ty)?.is_empty()
            {
                values.extend(opaque.add_result_type(input, ty, outcome, &mut post.edits)?);
            }
            value = CapturedValue::new(values, Vec::new());
            opaque.add_uncertain_dependencies(&mut value, false);
        } else if input.state.has_value_alternatives() {
            let opaque = opaque_inputs(&mut opaque, input, actuals, inputs)?;
            opaque.add_uncertain_dependencies(&mut value, true);
        }
        value.restrict_permission(value.readonly());
        // Coarse value roots are a may-set, not guaranteed derivation.
        let roots = match inputs {
            Inputs::Fresh => None,
            Inputs::Args(indices) => {
                let mut roots = RootSet::empty(input.view.local_count());
                for &index in indices {
                    let Some(argument) = arg_value_roots.get(index) else {
                        return Err(input.context.diagnostics.internal_error(format!(
                            "Borrow checker found out-of-range return-alias index {index} at call site"
                        )));
                    };
                    roots.union_with(argument);
                }
                Some(roots)
            }
            Inputs::Any => {
                let mut roots = RootSet::empty(input.view.local_count());
                for argument in arg_value_roots {
                    roots.union_with(argument);
                }
                Some(roots)
            }
        };
        post.results.push(CapturedResult {
            slot,
            value,
            roots,
            explicit_slot_payload: false,
            derivation: None,
        });
    }
    Ok(post)
}

fn captured_scalar(deps: DependencySet) -> CapturedValue {
    CapturedValue {
        alternatives: vec![ValueAlt {
            kind: PayloadKind::Scalar,
            deps,
        }],
        ..Default::default()
    }
}

fn result_type(
    input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
    dest: HirLocalDestination,
) -> Result<Option<TypeId>, BorrowCheckError> {
    let local = dest.local();
    let index = input.view.index_of(local).ok_or_else(|| {
        input
            .context
            .diagnostics
            .internal_error("Missing HIR call result local")
    })?;
    if !input.view.local_has_in_place_mutation_surface[index] {
        return Ok(None);
    }
    input
        .context
        .local_types
        .get(&local)
        .copied()
        .map(Some)
        .ok_or_else(|| {
            input
                .context
                .diagnostics
                .internal_error("Missing HIR call result type")
        })
}

fn heap_type(context: &BorrowTransferContext<'_>, ty: TypeId) -> Result<bool, BorrowCheckError> {
    Ok(classify_hir_type(ty, context.type_environment)?.has_in_place_mutation_surface())
}

/// Resolve arguments on demand and share their entry values across both Invoke lanes.
pub(super) struct CallActuals<'a> {
    args: &'a [CallArgumentTransfer],
    entries: InlineVec<Option<CallActual>>,
}

struct CallActual {
    place: Option<PlaceResolution>,
    is_copy: bool,
    value: Option<CallActualValue>,
}

struct CallActualValue {
    value: CapturedValue,
    heap: bool,
    authority: Option<CapturedAuthority>,
}

impl<'a> CallActuals<'a> {
    pub(super) fn new(args: &'a [CallArgumentTransfer]) -> Self {
        Self {
            args,
            entries: (0..args.len()).map(|_| None).collect(),
        }
    }

    pub(super) fn arguments(&self) -> &'a [CallArgumentTransfer] {
        self.args
    }

    fn argument(
        &self,
        input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
        index: usize,
    ) -> Result<&CallArgumentTransfer, BorrowCheckError> {
        self.args.get(index).ok_or_else(|| {
            input
                .context
                .diagnostics
                .internal_error("Allocation summary names a missing argument")
        })
    }

    pub(super) fn expression(
        &self,
        index: usize,
    ) -> Option<crate::compiler_frontend::hir::ids::HirValueId> {
        self.args.get(index).map(|arg| arg.argument)
    }

    fn entry(
        &mut self,
        input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
        index: usize,
    ) -> Result<&mut CallActual, BorrowCheckError> {
        let argument = self.argument(input, index)?.argument;
        Ok(self.entries[index].get_or_insert_with(|| {
            let expressions = input.context.expressions;
            let resolve = |place| resolve_place(input.view, input.state, expressions, place);
            let (place, is_copy) = match &expressions.expression(argument).kind {
                HirExpressionKind::Load(place) => (resolve(place), false),
                HirExpressionKind::Copy(place) => (resolve(place), true),
                _ => (None, false),
            };
            CallActual {
                place,
                is_copy,
                value: None,
            }
        }))
    }

    pub(super) fn install_presentation(
        &mut self,
        input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
        index: usize,
        held: &super::HeldCallOperand,
    ) -> Result<(), BorrowCheckError> {
        if !matches!(
            input
                .context
                .expressions
                .expression(self.args[index].argument)
                .kind,
            HirExpressionKind::Load(_)
        ) {
            // A wrapped presentation is captured as its ABI value.
            return Ok(());
        }
        let wrappers = input.state.held_call_operand_wrappers(held.key);
        let place = input
            .state
            .resolve_place_wrappers(wrappers, input.view.local_mutable)
            .ok_or_else(|| {
                input
                    .context
                    .diagnostics
                    .internal_error("Scheduled place operand has no acquired wrapper")
            })?;
        self.entries[index] = Some(CallActual {
            place: Some(place),
            is_copy: false,
            value: None,
        });
        Ok(())
    }

    pub(super) fn entry_place(
        &mut self,
        input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
        index: usize,
    ) -> Result<Option<&mut PlaceResolution>, BorrowCheckError> {
        let entry = self.entry(input, index)?;
        Ok(entry.place.as_mut().filter(|_| !entry.is_copy))
    }

    pub(super) fn entry_copy_source(
        &mut self,
        input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
        index: usize,
    ) -> Result<Option<&mut PlaceResolution>, BorrowCheckError> {
        let entry = self.entry(input, index)?;
        Ok(entry.place.as_mut().filter(|_| entry.is_copy))
    }

    fn root_entry(
        &mut self,
        input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
        index: usize,
    ) -> Result<&mut CallActual, BorrowCheckError> {
        let argument = self.argument(input, index)?.argument;
        let entry = self.entry(input, index)?;
        if entry.value.is_none() {
            let expression = input.context.expressions.expression(argument);
            let heap = heap_type(input.context, expression.ty)?;
            let value = if !heap && !input.state.has_value_alternatives() {
                CapturedValue::default()
            } else if expression.value_kind != ValueKind::Const
                && !entry.is_copy
                && let Some(place) = entry.place.as_mut()
            {
                input
                    .state
                    .load_place_content(place, input.view.local_mutable, !heap);
                let content = place
                    .content
                    .as_ref()
                    .expect("captured place requests content");
                let captured = capture_resolved_allocations(
                    input.view.local_mutable,
                    input.state,
                    Cow::Borrowed(content),
                    place.permission.wrapper_readonly_source.is_none(),
                );
                if heap {
                    captured
                } else {
                    captured.into_scalar()
                }
            } else if heap
                && entry.is_copy
                && let Some(source) = entry.place.as_mut()
            {
                let source = if input.state.has_alloc_edges() {
                    input
                        .state
                        .load_place_content(source, input.view.local_mutable, false);
                    source.content.as_ref()
                } else {
                    None
                };
                capture_copy(
                    &LayerValueContext {
                        context: input.context,
                        view: input.view,
                        block_id: input.block_id,
                        materialise_contents: input.stats.sparse,
                        materialise_replacement: false,
                    },
                    input.state,
                    argument,
                    source,
                    true,
                )
            } else {
                stored_values(
                    &LayerValueContext {
                        context: input.context,
                        view: input.view,
                        block_id: input.block_id,
                        materialise_contents: input.stats.sparse,
                        materialise_replacement: false,
                    },
                    input.state,
                    argument,
                    true,
                )?
            };
            entry.value = Some(CallActualValue {
                value,
                heap,
                authority: None,
            });
        }
        Ok(entry)
    }

    pub(super) fn root(
        &mut self,
        input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
        index: usize,
    ) -> Result<&CapturedValue, BorrowCheckError> {
        let actual = self.root_entry(input, index)?;
        Ok(&actual
            .value
            .as_ref()
            .expect("demanded entry value was captured")
            .value)
    }

    fn ty(
        &self,
        input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
        index: usize,
    ) -> Result<TypeId, BorrowCheckError> {
        let argument = self.argument(input, index)?.argument;
        Ok(input.context.expressions.expression(argument).ty)
    }
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn boundary_child(
    context: &BorrowTransferContext<'_>,
    ty: TypeId,
    step: CallField,
) -> Result<(FieldKey, TypeId), BorrowCheckError> {
    let Some((step, ty)) = step.hir_child(
        ty,
        context.type_environment,
        context.structs,
        context.choices,
    ) else {
        return Err(context
            .diagnostics
            .internal_error("Allocation summary path does not match caller type"));
    };
    Ok((field_key(step), ty))
}

fn field_key(step: CallFieldHir) -> FieldKey {
    match step {
        CallFieldHir::Field(id) => FieldKey::Field(id),
        CallFieldHir::UnmaterializedField(ordinal) => FieldKey::UnmaterializedField(ordinal),
        CallFieldHir::Payload { variant, field } => FieldKey::Payload { variant, field },
        CallFieldHir::Elem => FieldKey::Elem,
        CallFieldHir::MapKey => FieldKey::MapKey,
    }
}

fn allocation_alt(value: StoredValue) -> ValueAlt {
    ValueAlt::plain(PayloadKind::Allocation(value))
}

fn step(
    input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
    values: &CapturedValue,
    key: FieldKey,
) -> CapturedValue {
    let mut place = ResolvedPlace::from_capture(values);
    step_graph(input.state, input.view.local_mutable, &mut place, key);
    capture_graph_values(place)
}

fn step_graph(state: &BorrowState, mutable: &[bool], graph: &mut ResolvedPlace, key: FieldKey) {
    state.step_resolved(graph, key, mutable);
    state.mark_alloc_provenance_readonly(mutable, graph);
}

pub(super) fn capture_graph_values(place: ResolvedPlace) -> CapturedValue {
    CapturedValue {
        values: place
            .ids
            .into_iter()
            .map(|id| StoredValue {
                id,
                writable: !place.readonly,
            })
            .collect(),
        views: place.views,
        alternatives: place.alternatives,
    }
}

fn opaque_inputs<'a, 'b>(
    cache: &'b mut FxHashMap<Inputs<'a>, OpaqueInputs>,
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actuals: &mut CallActuals<'_>,
    sources: Inputs<'a>,
) -> Result<&'b mut OpaqueInputs, BorrowCheckError> {
    let scope = cache.len() as u32 + 1;
    match cache.entry(sources) {
        std::collections::hash_map::Entry::Occupied(entry) => Ok(entry.into_mut()),
        std::collections::hash_map::Entry::Vacant(entry) => {
            Ok(entry.insert(OpaqueInputs::new(input, actuals, sources, scope)?))
        }
    }
}

fn possible_dependencies(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actuals: &mut CallActuals<'_>,
    sources: Inputs<'_>,
) -> Result<DependencySet, BorrowCheckError> {
    let mut dependencies = DependencySet::new();
    if input.state.has_value_alternatives() {
        for index in 0..actuals.args.len() {
            match sources {
                Inputs::Fresh => break,
                Inputs::Args(indices) if !indices.contains(&index) => continue,
                _ => {}
            }
            let value = actuals.root(input, index)?;
            input
                .state
                .extend_possible_dependencies(value, &mut dependencies);
        }
        dependencies.sort_unstable();
        dependencies.dedup();
    }
    Ok(dependencies)
}

/// Without a validated shape, a result path may contain any compatible input path or an
/// unknown allocation. Both are separate from allocations of other types. The latter is one
/// nonsingular node per call site and type; opaque results in that class may share it.
#[derive(Default)]
struct OpaqueInputs {
    inputs: FxHashMap<TypeId, Vec<StoredValue>>,
    dependencies: DependencySet,
    built: FxHashSet<TypeId>,
    scope: u32,
}

impl OpaqueInputs {
    fn new(
        input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
        actuals: &mut CallActuals<'_>,
        sources: Inputs<'_>,
        scope: u32,
    ) -> Result<Self, BorrowCheckError> {
        let mut this = Self {
            scope,
            dependencies: possible_dependencies(input, actuals, sources)?,
            ..Self::default()
        };
        let mut active = FxHashSet::default();
        for index in 0..actuals.args.len() {
            match sources {
                Inputs::Fresh => break,
                Inputs::Args(indices) if !indices.contains(&index) => continue,
                _ => {}
            }
            let ty = actuals.ty(input, index)?;
            if heap_type(input.context, ty)? {
                let values = actuals.root(input, index)?.clone();
                this.visit_input(input, ty, values, &mut active)?;
            }
        }
        Ok(this)
    }

    fn add_uncertain_dependencies(&self, value: &mut CapturedValue, scalar: bool) {
        if !self.dependencies.is_empty() {
            value
                .alternatives
                .extend(value.values.iter().copied().map(allocation_alt));
            if scalar {
                value
                    .alternatives
                    .push(ValueAlt::plain(PayloadKind::Scalar));
            }
            value.alternatives.push(ValueAlt {
                kind: PayloadKind::Unknown,
                deps: self.dependencies.clone(),
            });
        }
    }

    fn has_inputs(&self) -> bool {
        !self.inputs.is_empty()
    }

    fn values(&self, ty: TypeId) -> Vec<StoredValue> {
        self.inputs.get(&ty).cloned().unwrap_or_default()
    }

    fn visit_input(
        &mut self,
        input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
        ty: TypeId,
        mut values: CapturedValue,
        active: &mut FxHashSet<TypeId>,
    ) -> Result<(), BorrowCheckError> {
        let seen = self.inputs.entry(ty).or_default();
        values.values.retain(|value| {
            if seen.contains(value) {
                return false;
            }
            seen.push(*value);
            true
        });
        if values.values.is_empty() {
            return Ok(());
        }
        // Validated source/HIR does not have recursive value layouts. Don't produce an
        // unbounded sequence of lazy allocation IDs if that invariant is broken upstream.
        if !active.insert(ty) {
            return Err(input
                .context
                .diagnostics
                .internal_error("Recursive runtime layout reached opaque call provenance"));
        }
        for (key, child) in heap_children(input.context, ty)? {
            self.visit_input(input, child, step(input, &values, key), active)?;
        }
        active.remove(&ty);
        Ok(())
    }

    fn add_result_type(
        &mut self,
        input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
        ty: TypeId,
        outcome: InvokeLane,
        edits: &mut Vec<CapturedEdit>,
    ) -> Result<Vec<StoredValue>, BorrowCheckError> {
        let error = matches!(outcome, InvokeLane::Error);
        let detached = input
            .state
            .opaque_call_id(input.current_order, error, 0, ty.0);
        let connected = input
            .state
            .opaque_call_id(input.current_order, error, self.scope, ty.0);
        if self.built.insert(ty) {
            for (key, child) in heap_children(input.context, ty)? {
                let mut unknown = self
                    .add_result_type(input, child, outcome, edits)?
                    .into_iter();
                let fresh = unknown
                    .next()
                    .expect("every opaque type has a fresh alternative");
                edits.push(opaque_child_store(detached, key, fresh));
                if self.has_inputs() {
                    for value in self.values(child).into_iter().chain([fresh]).chain(unknown) {
                        edits.push(opaque_child_store(connected, key, value));
                    }
                }
            }
        }
        let mut values = vec![StoredValue {
            id: detached,
            writable: true,
        }];
        if self.has_inputs() {
            values.push(StoredValue {
                id: connected,
                writable: true,
            });
        }
        Ok(values)
    }
}

fn opaque_child_store(holder: AllocId, key: FieldKey, value: StoredValue) -> CapturedEdit {
    let value = CapturedValue::new(vec![value], Vec::new());
    let store = if matches!(key, FieldKey::Elem | FieldKey::MapKey) {
        TypedStore::Family {
            receivers: SmallSet::One(holder),
            coverage: Coverage::Partial,
            update: FamilyUpdate::Extend(
                key,
                FamilyMember {
                    value,
                    at_most_once: false,
                },
            ),
        }
    } else {
        TypedStore::write_cells(
            AddressSet::from_cells([CellId::Projected(holder, key)], Coverage::Partial),
            value,
        )
    };
    CapturedEdit::Cell(store)
}

fn heap_children(
    context: &BorrowTransferContext<'_>,
    ty: TypeId,
) -> Result<Vec<(FieldKey, TypeId)>, BorrowCheckError> {
    let mut fields = Vec::new();
    let structure = context.type_environment.fields_for(ty).and_then(|_| {
        context
            .structs
            .iter()
            .find(|layout| layout.frontend_type_id == ty)
    });
    let choice = context.type_environment.variants_for(ty).and_then(|_| {
        context
            .choices
            .iter()
            .find(|layout| layout.frontend_type_id == ty)
    });
    // The HIR layout supplies the caller's field identity and lowered child type.
    CallField::for_each_child::<BorrowCheckError>(ty, context.type_environment, |selector, _| {
        let Some((key, child)) =
            selector.hir_child_with_layout(ty, context.type_environment, structure, choice)
        else {
            return Err(context
                .diagnostics
                .internal_error("Opaque call selector does not match caller type"));
        };
        if heap_type(context, child)? {
            fields.push((field_key(key), child));
        }
        Ok(())
    })?;
    Ok(fields)
}
