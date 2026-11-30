//! Bounded uncertainty and native call result capture.

#[cfg(test)]
mod tests;

use super::super::call_publication::{
    BindingEdit, CapturedBinding, CapturedDerivation, CapturedEdit, CapturedPost, CapturedResult,
};
use super::super::call_semantics::CallReturns;
use super::CallTransferContext;
use super::call_capture::{
    CallActuals, EntryCapture, MatchedAuthority, ReachLayout, ReachTypes, allocation_alt,
    capture_graph_values, heap_children, heap_type, step, step_graph,
};
use super::call_match::{
    MatchInput, canonicalise_capture, capture_dependencies, capture_dependencies_in,
    capture_derivation, merge_capture, rebase_opaque_clause, required, resolve_cell,
    resolve_object,
};
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    AllocId, CellId, FieldKey, WrapperId,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::{
    AddressSet, ResolvedPlace,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::publication::{
    FamilyMember, FamilyUpdate, PublicationCarriers, Replacement,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::retirement::AllocationRetirement;
use crate::compiler_frontend::analysis::borrow_checker::state::layout::OrderKey;
use crate::compiler_frontend::analysis::borrow_checker::state::roots::RootSet;
use crate::compiler_frontend::analysis::borrow_checker::state::store::TypedStore;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    AuthoredOccurrences, BorrowState, CapturedValue, Coverage, CutKey, DependencySet,
    ReceiverDependency, SmallSet, StoredValue, ValueAlt, ValueKind as PayloadKind, ViewedValue,
    remap_dependencies,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::{InlineVec, InvokeLane};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::{ExternalReturnAlias, ExternalReturnSlot};
use crate::compiler_frontend::hir::statements::HirLocalDestination;
use crate::compiler_frontend::public_call_summary::{CallField, allocation_error, typed};
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct CapturedUncertainty {
    pub bindings: Vec<CapturedBinding>,
    pub edits: Vec<CapturedEdit>,
    pub results: Vec<CapturedResult>,
    pub reaches: Vec<CapturedReach>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct CapturedReach {
    destination: typed::OpaqueDestination,
    layout: ReachLayout,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) roots: Vec<EntryCapture>,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) sources: CapturedSources,
    output: CapturedOutput,
    read_only: bool,
    provenance: ReachProvenance,
}

// Ordinary uncertainty allocates these descriptors in batches. Keep the I2 row budget.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<CapturedReach>() <= 344);

#[derive(Clone, Debug, PartialEq, Eq)]
enum CapturedOutput {
    None,
    // Only a direct cell or family has an address. This box replaces the former
    // single-element Vec without allocating for results or writable reaches.
    Cell(Box<(TypeId, AddressSet)>),
    // The slot itself is already in OpaqueDestination.
    Result(TypeId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ReachProvenance {
    Plain(Option<WrapperId>),
    Authored(Box<AuthoredReach>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AuthoredReach {
    key: CutKey,
    routes: Box<[(TypeId, AllocId)]>,
    dependencies: DependencySet,
    binding: Option<(std::ops::Range<usize>, CutKey)>,
    derivation: Option<WrapperId>,
}

/// A clause reads the matched predecessor, not stores made by its known
/// prefix or by another opaque destination in the tuple.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) struct CapturedSources {
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) values:
        FxHashMap<TypeId, CapturedValue>,
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) dependencies:
        DependencySet,
}

pub(super) fn capture_uncertainty(
    input: &impl MatchInput,
    clauses: &[typed::OpaqueClause],
    authority: Option<MatchedAuthority<'_>>,
) -> Result<CapturedUncertainty, InfrastructureFailure> {
    use typed::OpaqueDestination;
    let mut captured = CapturedUncertainty::default();
    let authoring = authority.and_then(|authority| {
        let (replay, order) = authority.replay?;
        Some((replay.cuts?, replay, order, authority.error))
    });
    for clause in clauses {
        let (sources, dependencies) =
            capture_opaque_sources(input, &clause.sources, authoring.is_some())?;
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
        reach.read_only = clause.access.restriction == Some(typed::Permission::ReadOnly);
        let derivation = capture_derivation(input, clause.access.derived_from.as_ref())?;
        reach.provenance = ReachProvenance::Plain(derivation);
        let first_binding = captured.bindings.len();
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
        if let Some((cuts, replay, order, error)) = authoring {
            let mut scalar_output = false;
            let mut outputs: Vec<_> = reach
                .location()
                .into_iter()
                .map(|&(ty, _)| ty)
                .chain(reach.result().map(|(_, ty)| ty))
                .filter(|ty| {
                    let allocation = reach.layout.types[ty].allocation;
                    scalar_output |= !allocation;
                    allocation
                })
                .collect();
            if let OpaqueDestination::WritableReach(bound) = &clause.destination {
                outputs.extend(reach.layout.types.iter().filter_map(|(&ty, shape)| {
                    let included = shape
                        .identity
                        .as_ref()
                        .is_some_and(|identity| bound.types.binary_search(identity).is_ok());
                    scalar_output |= included && !shape.allocation;
                    (included && shape.allocation).then_some(ty)
                }));
            }
            let bindings = first_binding..captured.bindings.len();
            if scalar_output || !outputs.is_empty() || !bindings.is_empty() {
                let clause = rebase_opaque_clause(input, replay, clause)?;
                let mut cuts = cuts.borrow_mut();
                let key = cuts.opaque(order, error, clause);
                let binding = (!bindings.is_empty()).then_some((bindings, key));
                // The initialiser follows all allocation children, not only
                // destinations named at the call boundary. Reserve those
                // same finite routes before publication so recursive shapes
                // and different clauses cannot share an unkeyed child.
                let mut types = FxHashSet::default();
                while let Some(ty) = outputs.pop() {
                    if types.insert(ty) {
                        outputs.extend(reach.layout.types[&ty].children.iter().filter_map(
                            |&(_, child)| reach.layout.types[&child].allocation.then_some(child),
                        ));
                    }
                }
                outputs.extend(types);
                outputs.sort_unstable();
                let routes: Box<[_]> = outputs
                    .into_iter()
                    .map(|ty| {
                        let id = input
                            .state()
                            .authored_opaque_route_id(order, error, key, ty.0);
                        cuts.record_opaque_backing(id, key);
                        (ty, id)
                    })
                    .collect();
                reach.provenance = ReachProvenance::Authored(Box::new(AuthoredReach {
                    key,
                    routes,
                    dependencies,
                    binding,
                    derivation,
                }));
            }
        }
        captured.reaches.push(reach);
    }
    Ok(captured)
}

fn capture_opaque_sources(
    input: &impl MatchInput,
    sources: &typed::OpaqueSources,
    authored: bool,
) -> Result<(CapturedSources, DependencySet), InfrastructureFailure> {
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
    let mut authored_dependencies = if authored {
        capture_dependencies_in(input, &sources.loans, true)?
    } else {
        Vec::new()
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
            if authored {
                let rows = value.occurrences();
                if rows.is_empty() {
                    authored_dependencies.extend(
                        value
                            .alternatives
                            .iter()
                            .flat_map(|alt| alt.deps.iter().cloned()),
                    );
                } else {
                    authored_dependencies
                        .extend(rows.iter().flat_map(|row| row.value.deps.iter().cloned()));
                }
            }
        })?;
    }
    captured.dependencies.sort_unstable();
    captured.dependencies.dedup();
    authored_dependencies.sort_unstable();
    authored_dependencies.dedup();
    Ok((captured, authored_dependencies))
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
            CapturedEdit::RouteCell { .. } | CapturedEdit::RouteFamily { .. } => false,
        });
        if !edits_match {
            return false;
        }
        capture.results.iter().all(|result| {
            self.results
                .remove(&result.slot)
                .is_some_and(|ty| suffix_value_matches(input, sources, ty, &result.value))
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
                PayloadKind::Scalar | PayloadKind::ScalarCut(_) => allocation != Some(true),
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

pub(super) fn writable_projection<'a>(
    input: &'a impl MatchInput,
    holder: &typed::ObjectRef,
    selector: CallField,
) -> Result<(Vec<AllocId>, FieldKey, Coverage, &'a EntryCapture), InfrastructureFailure> {
    let entry = resolve_object(input, holder)?;
    let field = required(input.field(required(entry.ty)?, selector))?;
    let coverage = entry.allocation_coverage.unwrap_or(Coverage::Partial);
    if entry.writable == Some(false) {
        return Ok((Vec::new(), field, coverage, entry));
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
            holders.extend_from_slice(&captured.views);
        }
        if holders.is_empty() && coverage == Coverage::Partial {
            return Err(unresolved_footprint_error());
        }
    }
    holders.sort_unstable();
    holders.dedup();
    Ok((holders, field, coverage, entry))
}

pub(super) fn resolve_writable_cell(
    input: &impl MatchInput,
    cell: &typed::CellPort,
) -> Result<AddressSet, InfrastructureFailure> {
    if let typed::CellPort::Edge(holder, selector) = cell {
        let (holders, field, coverage, entry) = writable_projection(input, holder, *selector)?;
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
        output: CapturedOutput::None,
        read_only: false,
        provenance: ReachProvenance::Plain(None),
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
            reach.output = CapturedOutput::Cell(Box::new((ty, address)));
        }
        OutputPort::Family(family) => {
            let cell = CellPort::Edge(family.receiver.clone(), family.selector);
            if !cell_may_write(input, &cell)? {
                return Err(allocation_error("bounded family target is read-only"));
            }
            let receiver = resolve_object(input, &family.receiver)?;
            let ty = required(input.field_value_type(required(receiver.ty)?, family.selector))?;
            required(reach.layout.types.get(&ty))?;
            let address = resolve_writable_cell(input, &cell)?;
            reach.output = CapturedOutput::Cell(Box::new((ty, address)));
        }
        OutputPort::Result(slot) => {
            let ty = required(input.result_type(*slot))?;
            required(reach.layout.types.get(&ty))?;
            reach.output = CapturedOutput::Result(ty);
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
        output: CapturedOutput::None,
        read_only: false,
        provenance: ReachProvenance::Plain(None),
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

pub(super) fn visit_bound_values(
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
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn location(
        &self,
    ) -> Option<&(TypeId, AddressSet)> {
        match &self.output {
            CapturedOutput::Cell(location) => Some(location),
            CapturedOutput::None | CapturedOutput::Result(_) => None,
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn location_mut(
        &mut self,
    ) -> Option<&mut (TypeId, AddressSet)> {
        match &mut self.output {
            CapturedOutput::Cell(location) => Some(location),
            CapturedOutput::None | CapturedOutput::Result(_) => None,
        }
    }

    fn result(&self) -> Option<(usize, TypeId)> {
        let CapturedOutput::Result(ty) = self.output else {
            return None;
        };
        let typed::OpaqueDestination::Location(typed::OutputPort::Result(slot)) = self.destination
        else {
            unreachable!("only a result destination captures a result type")
        };
        Some((slot, ty))
    }

    fn bound(&self) -> Option<&typed::ReachBound> {
        match &self.destination {
            typed::OpaqueDestination::WritableReach(bound) => Some(bound),
            typed::OpaqueDestination::Location(_) => None,
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn region(
        &self,
    ) -> typed::ReachKind {
        self.bound()
            .map_or(typed::ReachKind::Cell, |bound| bound.region)
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn writable_targets(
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
        if let Some((ty, address)) = self.location() {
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

    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn apply(
        &self,
        targets: FxHashMap<TypeId, Vec<CellId>>,
        state: &mut BorrowState,
        order: OrderKey,
    ) -> (PublicationCarriers, Option<CapturedResult>) {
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
                    if !member.occurrences().is_empty() {
                        member.extend_occurrences(std::iter::once(
                            ValueAlt::plain(PayloadKind::Absent).into(),
                        ));
                    }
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
            if self.initialises_retained_family() {
                for cell in cells {
                    let CellId::Projected(holder, key) = cell else {
                        unreachable!("a call allocation route has no wrapper slot");
                    };
                    receipt.append(state.record_constructed_value(holder, key, &value, false));
                }
            } else if !cells.is_empty() {
                receipt.append(
                    state.publish_store(
                        &TypedStore::write_cells(
                            AddressSet::from_cells(cells, Coverage::Partial),
                            value,
                        )
                        .with_explicit_slot_payload(),
                    ),
                );
            }
        }
        let result = self.result().map(|(slot, ty)| {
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
            CapturedResult {
                slot,
                value,
                roots: None,
                explicit_slot_payload: true,
                derivation: self.derivation().map(CapturedDerivation::Wrapper),
            }
        });
        (receipt, result)
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn initialises_retained_family(
        &self,
    ) -> bool {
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
        let authored = self.authored();
        let mut value = self.sources.values.get(&ty).cloned().unwrap_or_default();
        if descriptor.allocation {
            let fresh = if let Some(authored) = authored {
                let position = authored
                    .routes
                    .binary_search_by_key(&ty, |&(ty, _)| ty)
                    .expect("every allocation materialised by the clause has a reserved route");
                authored.routes[position].1
            } else {
                state.opaque_route_id(order, self.layout.error, &self.destination, ty.0)
            };
            let fresh = StoredValue {
                id: fresh,
                writable: !self.read_only,
            };
            value
                .alternatives
                .retain(|alt| alt.kind != PayloadKind::Absent);
            value.retain_occurrences(|row| row.value.kind != PayloadKind::Absent);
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
                        receipt
                            .append(state.record_constructed_value(fresh.id, key, &child, false));
                    }
                }
            }
        } else {
            // An independently computed scalar is possible at runtime, but
            // it is not a separate exact boundary alternative of an opaque
            // clause. All of the clause's present scalar rows share its key.
            if let Some(authored) = authored {
                let kind = PayloadKind::ScalarCut(authored.key);
                let mark_opaque = |alt: &mut ValueAlt| {
                    if alt.kind != PayloadKind::Absent {
                        alt.kind = kind;
                    }
                };
                value.alternatives.iter_mut().for_each(mark_opaque);
                value.alternatives.push(ValueAlt::plain(kind));
                if !value.occurrences().is_empty() {
                    value.for_occurrences(|row| mark_opaque(&mut row.value));
                    value.extend_occurrences(std::iter::once(ValueAlt::plain(kind).into()));
                } else if authored.derivation.is_some() || !authored.dependencies.is_empty() {
                    AuthoredOccurrences::extend(
                        &mut value.occurrences,
                        value.alternatives.iter().cloned().map(ViewedValue::from),
                    );
                }
            } else {
                value
                    .alternatives
                    .push(ValueAlt::plain(PayloadKind::Scalar));
            }
        }
        value.restrict_permission(self.read_only);
        if !self.sources.dependencies.is_empty() {
            for alternative in &mut value.alternatives {
                alternative
                    .deps
                    .extend_from_slice(&self.sources.dependencies);
                alternative.deps.sort_unstable();
                alternative.deps.dedup();
            }
        }
        if let Some(authored) = authored {
            if descriptor.allocation && value.occurrences().is_empty() {
                AuthoredOccurrences::extend(
                    &mut value.occurrences,
                    value
                        .values
                        .iter()
                        .copied()
                        .map(allocation_alt)
                        .map(ViewedValue::from),
                );
            }
            if authored.derivation.is_some() || !authored.dependencies.is_empty() {
                value.for_occurrences(|row| {
                    if row.value.kind == PayloadKind::Absent {
                        return;
                    }
                    row.value.deps.extend_from_slice(&authored.dependencies);
                    row.value.deps.sort_unstable();
                    row.value.deps.dedup();
                    row.derivation = authored.derivation.or(row.derivation);
                });
            }
        }
        canonicalise_capture(&mut value);
        value
    }

    fn authored(&self) -> Option<&AuthoredReach> {
        match &self.provenance {
            ReachProvenance::Plain(_) => None,
            ReachProvenance::Authored(authored) => Some(authored),
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn derivation(
        &self,
    ) -> Option<WrapperId> {
        match &self.provenance {
            ReachProvenance::Plain(derivation) => *derivation,
            ReachProvenance::Authored(authored) => authored.derivation,
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn remap_provenance(
        &mut self,
        state: &BorrowState,
        retirement: AllocationRetirement,
    ) {
        // A plain derivation cannot keep a retiring wrapper, but authored
        // evidence still names that wrapper's prior occurrence.
        match &mut self.provenance {
            ReachProvenance::Plain(derivation) => {
                *derivation =
                    derivation.filter(|&wrapper| retirement.remap_wrapper(wrapper) == wrapper);
            }
            ReachProvenance::Authored(authored) => {
                authored.derivation = authored
                    .derivation
                    .map(|wrapper| retirement.remap_wrapper(wrapper));
                remap_dependencies(&mut authored.dependencies, |mut id| {
                    retirement.remap_id(state, &mut id);
                    id
                });
            }
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn binding_cut(
        &self,
    ) -> Option<&(std::ops::Range<usize>, CutKey)> {
        self.authored()?.binding.as_ref()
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

pub(super) fn captured_scalar(deps: DependencySet) -> CapturedValue {
    CapturedValue {
        alternatives: vec![ValueAlt {
            kind: PayloadKind::Scalar,
            deps,
        }],
        ..Default::default()
    }
}

pub(super) fn result_type(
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
        for index in 0..actuals.arguments().len() {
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
        for index in 0..actuals.arguments().len() {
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
