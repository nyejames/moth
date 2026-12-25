//! Predecessor captures and immutable reachable call shape.

use super::super::call_publication::OrderedFreshStorage;
use super::CallTransferContext;
use super::call_match::{
    MatchInput, known_qualified_coverage, qualified_allocation_coverage, required,
    selected_components,
};
use super::call_sparse::PresentationSite;
use super::layer::{
    LayerValueContext, Restriction, capture_copy, capture_resolved_allocations, cell_restriction,
    referent_restriction, resolve_place, stored_values,
};
use super::operands::CallArgumentTransfer;
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::bindings::{
    BindingTarget, Origin,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    AllocId, CellId, FieldKey, WrapperId,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::{
    AddressSet, PlaceResolution, ResolvedPlace,
};
use crate::compiler_frontend::analysis::borrow_checker::state::layout::OrderKey;
use crate::compiler_frontend::analysis::borrow_checker::state::roots::RootSet;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, CapturedValue, Coverage, SmallSet, StoredValue, ValueAlt, ValueKind as PayloadKind,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::{
    BorrowTransferContext, InlineVec, OperationView,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTypeIdentity, project_type_id_to_canonical_identity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::ReadOnlyAccess;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::hir_datatypes::classify_hir_type;
use crate::compiler_frontend::hir::ids::HirValueId;
use crate::compiler_frontend::hir::statements::{CallOperandKey, CallOperandSiteId};
#[cfg(test)]
use crate::compiler_frontend::public_call_summary::allocation_error;
use crate::compiler_frontend::public_call_summary::{CallField, CallFieldHir, typed};
#[cfg(feature = "detailed_timers")]
use crate::timing::TimingMetric;
use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use typed::lane::{Lane, OrderedFactor, ReturningFactor};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) enum BoundaryChoice {
    Cell(CellId),
    View(AllocId),
    Expression(HirValueId),
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn boundary_choice(
    context: &BorrowTransferContext<'_>,
    view: crate::compiler_frontend::analysis::borrow_checker::transfer::OperationView<'_>,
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
    /// Caller storage traversed before reaching this entry value.
    pub selection_traversal: SmallSet<CellId>,
    pub selection_traversal_coverage: Option<Coverage>,
    /// This port observes a cell; intermediate wrapper facts are for guards,
    /// not targets that a certificate may link or rebind.
    pub cell_only: bool,
    pub route_wrapper: Option<WrapperId>,
    pub value: CapturedValue,
    /// The caller formal and selector of an unchanged whole shared load.
    /// This identifies the occurrence, not a representative of its family.
    pub scoped_entry_value: Option<typed::PortId>,
    pub allocation_coverage: Option<Coverage>,
    /// Every value here would sit inside an element of a collection known to be empty.
    pub is_vacant: bool,
    pub derivation: Option<WrapperId>,
    pub derivation_roots: Option<RootSet>,
    pub origin: Option<Origin>,
    pub roots: Option<RootSet>,
    pub ty: Option<TypeId>,
    pub authority: CapturedAuthority,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct CapturedAuthority {
    pub(super) actor: Option<usize>,
    pub(super) cell: Option<Restriction>,
    pub(super) referent: Option<Restriction>,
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

fn selection_traversal(place: &PlaceResolution) -> (SmallSet<CellId>, Coverage) {
    let mut cells = place.traversal.clone();
    for &cell in place.address.selection_prefix() {
        cells.insert(cell);
    }
    let coverage = if place.traversal_coverage == Coverage::Partial
        || place.address.selection_prefix_coverage() == Coverage::Partial
    {
        Coverage::Partial
    } else {
        Coverage::Complete
    };
    (cells, coverage)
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
    let cell = cell_restriction(&place);
    let origin = place.captured_origin();
    let derivation = origin
        .map(|origin| origin.wrapper)
        .or_else(|| place.projection_owner());
    let (selection_traversal, selection_traversal_coverage) = selection_traversal(&place);
    let content = required(place.content)?;
    let coverage = content.holder_coverage();
    let referent = heap
        .then(|| referent_restriction(state, mutable, &content))
        .flatten();
    let mut value = if heap {
        capture_graph_values(content)
    } else {
        CapturedValue {
            alternatives: content.alternatives,
            ..Default::default()
        }
    };
    value.restrict_permission(referent.is_some());
    Ok(EntryCapture {
        ty: Some(ty),
        address: Some(place.address),
        selection_traversal,
        selection_traversal_coverage: Some(selection_traversal_coverage),
        value,
        allocation_coverage: heap.then_some(coverage),
        origin,
        derivation_roots: Some(state.derived_roots_from_source(local)),
        derivation,
        writable: Some(cell.is_none()),
        authority: CapturedAuthority {
            actor: Some(local),
            cell,
            referent,
        },
        ..Default::default()
    })
}

fn ordered_factors(lane: &Lane) -> impl Iterator<Item = &OrderedFactor> {
    // Admission and support projection preserve a packed ordered prefix.
    lane.factors().iter().map_while(|factor| match factor {
        Lane::Ordered(factor) => Some(factor.as_ref()),
        _ => None,
    })
}

pub(super) fn qualified_ordered_factor<'a>(
    lane: &'a Lane,
    selection: Option<&[typed::SupportId]>,
) -> Option<&'a OrderedFactor> {
    ordered_factors(lane)
        .take_while(|factor| factor.stream().is_qualified())
        .find(|factor| {
            selection.is_none_or(|supports| supports.contains(&factor.stream().support()))
        })
}

pub(super) fn preserve_qualified_projection(
    place: &mut PlaceResolution,
    qualified: impl FnOnce() -> bool,
) {
    // Only the supplying holders determine the address. An unknown value
    // in that address must not hide the definite cell that supplied it.
    if place.address.may_coverage() == Coverage::Complete
        && place.final_projection().is_some_and(|(holders, _)| {
            !holders.alternatives.is_empty()
                && qualified()
                && known_qualified_coverage(Coverage::Complete, &holders.alternatives)
                    == Coverage::Partial
        })
    {
        place.address.mark_partial();
    }
}

pub(super) fn capture_typed_actuals<'descriptor>(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actuals: &mut CallActuals<'_>,
    ports: &[typed::EntryPort],
    qualified: impl FnOnce() -> Option<&'descriptor OrderedFactor>,
    site: Option<CallOperandSiteId>,
    check_permissions: bool,
) -> Result<InlineVec<EntryCapture>, BorrowCheckError> {
    if ports.is_empty() {
        return Ok(InlineVec::Empty);
    }
    if let Some(fresh) = qualified() {
        capture_typed_actuals_in::<true>(
            input,
            actuals,
            ports,
            site,
            check_permissions,
            Some(fresh),
        )
    } else {
        capture_typed_actuals_in::<false>(input, actuals, ports, site, check_permissions, None)
    }
}

fn capture_typed_actuals_in<const QUALIFIED: bool>(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actuals: &mut CallActuals<'_>,
    ports: &[typed::EntryPort],
    site: Option<CallOperandSiteId>,
    check_permissions: bool,
    fresh: Option<&OrderedFactor>,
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
    let mut capture_value = |at: usize,
                             port: &EntryPort,
                             types_only: bool|
     -> Result<EntryCapture, BorrowCheckError> {
        let (parameter, selectors) = match port {
            EntryPort::Wrapper(index)
            | EntryPort::Immediate(index)
            | EntryPort::Terminal(index) => (*index, &[][..]),
            EntryPort::Value { parameter, path } => (*parameter, path.as_ref()),
            EntryPort::Edge(..) => unreachable!("edges are captured after holder values"),
        };
        let argument = actuals.argument(input, parameter)?.argument;
        let expression = input.context.expressions.expression(argument);
        let ty = expression.ty;
        let place_argument = matches!(expression.kind, HirExpressionKind::Load(_));
        if types_only {
            let mut ty = ty;
            for &selector in selectors {
                (_, ty) = boundary_child(input.context, ty, selector)?;
            }
            return Ok(EntryCapture {
                ty: Some(ty),
                ..Default::default()
            });
        }
        let derivation_roots = matches!(port, EntryPort::Value { .. }).then(|| {
            super::alias_derivation_roots_from_expression(
                input.view,
                input.state,
                input.context.expressions,
                argument,
            )
        });
        let mut entry = {
            let actual = actuals.root_entry::<QUALIFIED>(input, parameter)?;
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
                let (traversal, coverage) = selection_traversal(place);
                capture.selection_traversal = traversal;
                capture.selection_traversal_coverage = Some(coverage);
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
            } else {
                capture.selection_traversal_coverage = Some(Coverage::Partial);
            }
            if actual.heap {
                capture.allocation_coverage =
                    Some(place.and_then(|place| place.content.as_ref()).map_or_else(
                        || ResolvedPlace::from_capture(&capture.value).holder_coverage(),
                        ResolvedPlace::holder_coverage,
                    ));
            }
            if QUALIFIED {
                capture.allocation_coverage = if actual.heap
                    && place.is_some_and(|place| place.address.may_coverage() == Coverage::Partial)
                {
                    // A retained observation can supply known values, but
                    // cannot close an unknown address on the actual route.
                    Some(Coverage::Partial)
                } else {
                    qualified_allocation_coverage(&capture)
                };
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
            entry = capture_entry_edge_in::<QUALIFIED>(
                input.context,
                input.state,
                input.view.local_mutable,
                &entry,
                selector,
            )?;
        }
        entry.scoped_entry_value = input
            .event_entry
            .and_then(|replay| replay.scoped_values)
            .and_then(|ports| ports.get(&(input.current_order, typed::PortId(at as u32))))
            .copied();
        Ok(entry)
    };
    let mut captured: InlineVec<_> = ports.iter().map(|_| EntryCapture::default()).collect();
    for (at, port) in ports.iter().enumerate() {
        if (selected(at) || holders.contains(&at)) && !matches!(port, EntryPort::Edge(..)) {
            captured[at] = capture_value(at, port, false)?;
        }
    }
    if let Some(((projected, supports), fresh)) = projection.zip(fresh) {
        use typed::guard::{IdentityKind, ProjectionCongruence};

        let ordered = || {
            ordered_factors(&projected.success)
                .filter(|factor| supports.contains(&factor.stream().support()))
        };
        let holder = |edge: typed::PortId| match fresh.descriptor.ports[edge.0 as usize] {
            EntryPort::Edge(holder, _) => Some(holder),
            _ => None,
        };
        let fresh_holders = || {
            ordered()
                .filter(|factor| factor.stream().is_qualified())
                .flat_map(|factor| factor.stream().operations())
                .filter_map(|(edge, _)| holder(edge))
        };
        // Ancestors without a selected writer support can still witness
        // complete holder choices. Do not capture their graph for a
        // singular stream or for selector-only collision evidence.
        let split = fresh_holders().any(|holder| {
            let entry = &captured[holder.0 as usize];
            entry.allocation_coverage == Some(Coverage::Complete) && entry.value.values.len() > 1
        });
        let mixed = projected.success.factors().len() > 1;
        if split || mixed {
            let congruence = ProjectionCongruence::new(ports);
            let mut predecessors = SmallSet::Empty;
            let mut types = SmallSet::Empty;
            let add_ancestors = |port: typed::PortId, targets: &mut SmallSet<typed::PortId>| {
                if captured[port.0 as usize].ty.is_some() {
                    congruence.visit_ancestry(port, |kind, ancestor| {
                        if kind == IdentityKind::Allocation
                            && captured[ancestor.0 as usize].ty.is_none()
                        {
                            targets.insert(ancestor);
                        }
                    });
                }
            };
            if split {
                for port in fresh_holders() {
                    add_ancestors(port, &mut predecessors);
                }
            }
            if mixed {
                // Both footprints must resolve through the caller's
                // actual type and HIR layout, even when a prefix is not
                // selected as an allocation observation.
                for port in
                    ordered()
                        .flat_map(|factor| factor.stream().operations())
                        .map(|(edge, _)| edge)
                        .chain(fresh.descriptor.snapshot_cells.iter().filter_map(
                            |&(support, edge)| supports.contains(&support).then_some(edge),
                        ))
                        .filter_map(holder)
                {
                    add_ancestors(port, &mut types);
                    if split
                        && captured[port.0 as usize].allocation_coverage == Some(Coverage::Partial)
                    {
                        add_ancestors(port, &mut predecessors);
                    }
                }
            }
            for &port in predecessors.as_slice() {
                let at = port.0 as usize;
                captured[at] = capture_value(at, &ports[at], false)?;
            }
            for &port in types.as_slice() {
                let at = port.0 as usize;
                if captured[at].ty.is_none() {
                    captured[at] = capture_value(at, &ports[at], true)?;
                }
            }
        }
    }
    for (at, port) in ports.iter().enumerate() {
        if selected(at)
            && let EntryPort::Edge(holder, selector) = port
        {
            captured[at] = capture_entry_edge_in::<QUALIFIED>(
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

pub(in crate::compiler_frontend::analysis::borrow_checker) fn capture_entry_edge(
    context: &BorrowTransferContext<'_>,
    state: &BorrowState,
    mutable: &[bool],
    entry: &EntryCapture,
    selector: CallField,
) -> Result<EntryCapture, BorrowCheckError> {
    capture_entry_edge_in::<false>(context, state, mutable, entry, selector)
}

fn capture_entry_edge_in<const QUALIFIED: bool>(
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
    let mut address = if graph.ids.is_empty() {
        // Views distinguish occurrences of a physical holder, not extra cells.
        let mut address = AddressSet::from_cells(
            graph.views.iter().map(|&id| CellId::Projected(id, key)),
            graph.holder_coverage(),
        );
        state.capture_holder_views(&mut address, &graph.views);
        for alternative in &graph.alternatives {
            if alternative.kind == PayloadKind::Unknown {
                address.add_retained_dependencies(&alternative.deps);
            }
        }
        address
    } else {
        state.project_addresses(&graph, key)
    };
    if matches!(address.cells(), [CellId::Projected(holder, _)] if state.alloc_singular(*holder)) {
        address = address.with_singleton_proof();
    }
    let allocation = heap_type(context, ty)?;
    let (value, coverage, referent) = if allocation {
        step_graph(state, mutable, &mut graph, key);
        // The supplying cell was computed from the incoming holder. Its
        // payload may be unknown without making that supplying cell uncertain.
        let coverage = graph.holder_coverage();
        let coverage = if QUALIFIED {
            known_qualified_coverage(coverage, &graph.alternatives)
        } else {
            coverage
        };
        let referent = referent_restriction(state, mutable, &graph);
        let mut value = capture_graph_values(graph);
        value.restrict_permission(referent.is_some());
        (value, Some(coverage), referent)
    } else {
        (state.capture_scalar_projection(&graph, key), None, None)
    };
    let mut selection_traversal = entry.selection_traversal.clone();
    if let Some(parent) = &entry.address {
        for &cell in parent.cells().iter().chain(parent.selection_prefix()) {
            selection_traversal.insert(cell);
        }
    }
    let selection_traversal_coverage = if entry.selection_traversal_coverage
        == Some(Coverage::Partial)
        || entry.address.as_ref().is_some_and(|address| {
            address.may_coverage() == Coverage::Partial
                || address.selection_prefix_coverage() == Coverage::Partial
        }) {
        Some(Coverage::Partial)
    } else {
        entry.selection_traversal_coverage
    };
    let is_vacant = entry.is_vacant
        || address.may_coverage() == Coverage::Complete
            && !address.cells().is_empty()
            && address.cells().iter().all(|&cell| {
                matches!(cell, CellId::Projected(holder, key)
                    if state.alloc_group_proves_empty(holder, key))
            });
    Ok(EntryCapture {
        address: Some(address),
        is_vacant,
        selection_traversal,
        selection_traversal_coverage,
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
            selection_traversal: SmallSet::Empty,
            selection_traversal_coverage: None,
            cell_only: false,
            route_wrapper: None,
            value: CapturedValue::default(),
            scoped_entry_value: None,
            allocation_coverage: None,
            is_vacant: false,
            derivation: None,
            derivation_roots: None,
            origin: None,
            roots: None,
            ty: None,
            authority: CapturedAuthority::default(),
        }
    }
}

pub(super) type ReachTypes = FxHashMap<TypeId, ReachType>;

pub(super) type CallSite = (crate::compiler_frontend::hir::ids::BlockId, OrderKey);

#[derive(Default)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct TypedCallCache {
    reach: RefCell<FxHashMap<InlineVec<TypeId>, Rc<ReachTypes>>>,
    pub(super) bases: RefCell<FxHashMap<PresentationSite, Rc<[typed::guard::Predicate]>>>,
}

#[derive(Clone, Copy)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct CallMatchSite<'a, 'hir> {
    pub context: &'a BorrowTransferContext<'hir>,
    pub state: &'a BorrowState,
    pub operations: OperationView<'a>,
    pub block: crate::compiler_frontend::hir::ids::BlockId,
    pub order: OrderKey,
}

impl CallMatchSite<'_, '_> {
    pub(super) fn ordered_fresh_storage(self, error: bool) -> OrderedFreshStorage {
        OrderedFreshStorage {
            order: self.order,
            error,
            recent: self
                .state
                .block_may_repeat(self.block, self.operations.block_successors),
        }
    }
}

pub(super) struct CallerMatch<'a, 'hir> {
    pub(super) state: &'a BorrowState,
    pub(super) context: &'a BorrowTransferContext<'hir>,
    pub(super) actuals: &'a [EntryCapture],
    pub(super) retained: BTreeMap<&'a typed::ObjectRef, EntryCapture>,
    pub(super) result_types: &'a [TypeId],
    pub(super) congruence: &'a typed::guard::ProjectionCongruence,
    pub(super) local_mutable: &'a [bool],
    pub(super) reach: Option<ReachLayout>,
}

impl MatchInput for CallerMatch<'_, '_> {
    fn state(&self) -> &BorrowState {
        self.state
    }

    fn entry(&self, port: typed::PortId) -> Option<&EntryCapture> {
        self.actuals.get(port.0 as usize)
    }

    fn congruence(&self) -> &typed::guard::ProjectionCongruence {
        self.congruence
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

#[allow(clippy::too_many_arguments)]
pub(super) fn with_call_match<R>(
    site: CallMatchSite<'_, '_>,
    entries: &[EntryCapture],
    congruence: &typed::guard::ProjectionCongruence,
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
        lane.visit_returning_factors(|guarded, front| {
            let ReturningFactor::Snapshot(product) = front else {
                // Ordered streams name surviving objects during publication;
                // their admitted closed layouts require no retained graph walk.
                return Ok(());
            };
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
        congruence,
    })
    .map_err(Into::into)
}

pub(super) fn reachable_call_types(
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
        ObjectRef::Exact(ExportPort::Cell(path) | ExportPort::RetainedSlot(path)) => parameters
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

pub(super) fn heap_type(
    context: &BorrowTransferContext<'_>,
    ty: TypeId,
) -> Result<bool, BorrowCheckError> {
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
        held: &crate::compiler_frontend::analysis::borrow_checker::transfer::access::operand_index::HeldCallOperand,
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

    fn root_entry<const QUALIFIED: bool>(
        &mut self,
        input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
        index: usize,
    ) -> Result<&mut CallActual, BorrowCheckError> {
        let argument = self.argument(input, index)?.argument;
        let entry = self.entry(input, index)?;
        if entry.value.is_none() {
            let expression = input.context.expressions.expression(argument);
            let heap = heap_type(input.context, expression.ty)?;
            // A closure introduces loans of its own, even when nothing is tracked yet.
            let forms_loans = matches!(expression.kind, HirExpressionKind::Closure { .. });
            let value = if !heap && !forms_loans && !input.state.has_value_alternatives() {
                CapturedValue::default()
            } else if expression.value_kind != ValueKind::Const
                && !entry.is_copy
                && let Some(place) = entry.place.as_mut()
            {
                if QUALIFIED {
                    preserve_qualified_projection(place, || true);
                }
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
                    place.wrapper_readonly_source().is_none(),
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
        let actual = self.root_entry::<false>(input, index)?;
        Ok(&actual
            .value
            .as_ref()
            .expect("demanded entry value was captured")
            .value)
    }

    pub(super) fn ty(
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

pub(super) fn allocation_alt(value: StoredValue) -> ValueAlt {
    ValueAlt::plain(PayloadKind::Allocation(value))
}

pub(super) fn step(
    input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
    values: &CapturedValue,
    key: FieldKey,
) -> CapturedValue {
    let mut place = ResolvedPlace::from_capture(values);
    step_graph(input.state, input.view.local_mutable, &mut place, key);
    capture_graph_values(place)
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn step_graph(
    state: &BorrowState,
    mutable: &[bool],
    graph: &mut ResolvedPlace,
    key: FieldKey,
) {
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

pub(super) fn heap_children(
    context: &BorrowTransferContext<'_>,
    ty: TypeId,
) -> Result<Vec<(FieldKey, TypeId)>, BorrowCheckError> {
    let mut fields = Vec::new();
    let definition = context.type_environment.custom_type_for(ty);
    let structure = definition
        .filter(|definition| !definition.fields.is_empty())
        .and_then(|_| {
            context
                .structs
                .iter()
                .find(|layout| layout.frontend_type_id == ty)
        });
    let choice = definition
        .filter(|definition| definition.has_variants())
        .and_then(|_| {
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
