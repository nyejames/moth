//! Encode boundary results, retained identities and entry-state edits.

#[cfg(test)]
#[path = "tests/export.rs"]
mod tests;

use super::index::SparseFunction;
use super::is_heap;
use super::support::ProjectedSupport;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::bindings::BoundaryBinding;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    AllocId, CellId, WrapperId,
};
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, CapturedValue, ValueAlt, ValueKind as PayloadKind,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::InlineVec;
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_capture::{
    BoundaryChoice, EntryCapture, boundary_child,
};
use crate::compiler_frontend::analysis::borrow_checker::{
    BorrowCheckError, BorrowChecker, state, transfer,
};
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::public_call_summary::typed::guard::{GuardFacts, IdentityKind};
use crate::compiler_frontend::public_call_summary::typed::{EntryPort, PortId, ReachKind};
use crate::compiler_frontend::public_call_summary::{
    CallField, CallParameterPath, CallResultPath, typed,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct EncodedFamily {
    members: Vec<(typed::ValueRef, typed::Occurrence)>,
    loans: Vec<(usize, state::DependencySet)>,
}

#[derive(Clone, Copy)]
pub(super) enum LoanValue {
    Result(usize),
    Cell(usize, usize),
    Family(usize, usize),
}

/// Entry occurrences that identify one formal-relative source, not just a referent.
#[derive(Default)]
pub(super) struct EntryValueViews(FxHashMap<AllocId, Option<PortId>>);

#[derive(Clone, Copy)]
struct BoundaryValue<'a> {
    value: &'a ValueAlt,
    route: Option<PortId>,
}

impl EntryValueViews {
    pub(super) fn new(state: &BorrowState, entries: &[(PortId, EntryCapture)]) -> Self {
        let mut sources = FxHashMap::default();
        for (port, entry) in entries {
            let value = &entry.value;
            let single = value.values.len() == 1 && value.views.len() == 1;
            for &view in &value.views {
                let Some(source) = state.entry_view_source(view) else {
                    continue;
                };
                sources
                    .entry(view)
                    .and_modify(|source| *source = None)
                    .or_insert((single && source == port.0).then_some(*port));
            }
        }
        Self(sources)
    }

    fn route(
        &self,
        state: &BorrowState,
        value: &ValueAlt,
        views: impl IntoIterator<Item = AllocId>,
    ) -> Option<PortId> {
        let PayloadKind::Allocation(value) = value.kind else {
            return None;
        };
        if self.0.is_empty() {
            return None;
        }
        let mut source = None;
        for view in views {
            if state.view_contains_allocation(view, value.id) {
                let port = self.0.get(&view).copied().flatten()?;
                // A join can retain several views of one allocation without
                // pairing them with payload permissions or receiver loans.
                if source.is_some_and(|prior| prior != port) {
                    return None;
                }
                source = Some(port);
            }
        }
        source
    }

    fn cell_route(&self, state: &BorrowState, cell: CellId, value: &ValueAlt) -> Option<PortId> {
        self.route(state, value, state.boundary_cell_value_views(cell))
    }

    fn cell_values<'a>(
        &self,
        state: &'a BorrowState,
        cell: CellId,
        plain: &'a [ValueAlt],
    ) -> impl Iterator<Item = BoundaryValue<'a>> {
        plain.iter().map(move |value| BoundaryValue {
            value,
            route: self.cell_route(state, cell, value),
        })
    }
}

#[derive(Clone)]
pub(super) struct BoundaryExport<'a, 'hir> {
    pub(super) uncovered: BTreeMap<typed::OutputPort, OpaqueExport>,
    pub(super) checker: &'a BorrowChecker<'hir>,
    pub(super) transfer: &'a transfer::BorrowTransferContext<'hir>,
    pub(super) state: &'a BorrowState,
    pub(super) acyclic: bool,
    pub(super) entries: &'a [(PortId, EntryCapture)],
    pub(super) facts: &'a GuardFacts,
    pub(super) entry_ports: &'a [EntryPort],
    pub(super) entry_allocations: &'a FxHashMap<AllocId, PortId>,
    pub(super) entry_views: &'a EntryValueViews,
    pub(super) retained: FxHashMap<AllocId, typed::ObjectRef>,
    pub(super) retained_cells: FxHashMap<CellId, (typed::ObjectRef, CallField)>,
    pub(super) untouched: Vec<UntouchedPart>,
    pub(super) loans: Vec<(LoanValue, state::DependencySet)>,
    pub(super) post: typed::Post,
}

/// A field or member of an exported new value that nothing in this function replaced.
#[derive(Clone)]
pub(super) struct UntouchedPart {
    holder: typed::ObjectRef,
    selector: CallField,
    cell: CellId,
    id: AllocId,
    ty: TypeId,
}

#[derive(Clone)]
pub(super) struct OpaqueExport {
    ty: TypeId,
    access: typed::PathAccess,
    sources: typed::OpaqueSources,
    loans: state::DependencySet,
}

impl BoundaryExport<'_, '_> {
    fn result(&mut self, slot: usize, ty: TypeId, value: BoundaryValue<'_>) {
        let location = typed::ExportPort::Result(CallResultPath {
            slot,
            path: Vec::new(),
        });
        if let Some(descriptor) = self.value(value, ty, Some(location)) {
            if !value.value.deps.is_empty() {
                self.loans.push((
                    LoanValue::Result(self.post.results.len()),
                    value.value.deps.clone(),
                ));
            }
            self.post.results.push((slot, descriptor));
        } else {
            self.uncovered_value(typed::OutputPort::Result(slot), ty, Some(value));
        }
    }

    fn bound(
        &self,
        region: ReachKind,
        root_types: impl IntoIterator<Item = (PortId, TypeId)>,
        target: TypeId,
    ) -> Option<typed::ReachBound> {
        let identity = self.checker.project_type(target)?;
        let env = self.checker.type_environment;
        let mut roots = Vec::new();
        let mut seen = FxHashSet::default();
        let mut pending = Vec::new();
        for (root, ty) in root_types {
            seen.clear();
            pending.push(ty);
            while let Some(ty) = pending.pop() {
                if ty == target {
                    roots.push(root);
                    pending.clear();
                    break;
                }
                if region != ReachKind::Cell && seen.insert(ty) {
                    let _: Result<(), std::convert::Infallible> =
                        CallField::for_each_child(ty, env, |_, child| {
                            pending.push(child);
                            Ok(())
                        });
                }
            }
        }
        roots.sort_unstable();
        roots.dedup();
        (!roots.is_empty()).then_some(typed::ReachBound {
            roots,
            region,
            types: vec![identity],
        })
    }

    fn value_bound(&self, ty: TypeId) -> Option<typed::ReachBound> {
        self.bound(
            ReachKind::EntryStructure,
            self.entries
                .iter()
                .filter_map(|(port, entry)| Some((*port, entry.ty?))),
            ty,
        )
    }

    fn readable_entries(&self) -> impl Iterator<Item = (PortId, TypeId)> + '_ {
        self.entries.iter().filter_map(|(port, entry)| {
            matches!(
                self.entry_ports[port.0 as usize],
                EntryPort::Value { .. } | EntryPort::Immediate(_)
            )
            .then_some((*port, entry.ty?))
        })
    }

    fn uncovered_value(
        &mut self,
        location: typed::OutputPort,
        ty: TypeId,
        observed: Option<BoundaryValue<'_>>,
    ) {
        let value = observed.map(|observed| observed.value);
        use typed::OpaqueSource;
        let mut sources = typed::OpaqueSources::default();
        let mut loans = Vec::new();
        let mut seen = FxHashSet::default();
        let mut pending = vec![(
            ty,
            value
                .cloned()
                .unwrap_or_else(|| ValueAlt::plain(PayloadKind::Unknown)),
            observed.and_then(|observed| observed.route),
        )];
        while let Some((ty, value, route)) = pending.pop() {
            let mut exact_scalar = false;
            for id in value.deps.iter().flat_map(|dep| dep.entries()) {
                if let Some(port) = self.state.entry_scalar_source(*id).map(PortId) {
                    sources.dependencies.push(OpaqueSource::Value(port));
                    if self
                        .readable_entries()
                        .any(|(entry, source_ty)| entry == port && source_ty == ty)
                    {
                        sources.values.push(OpaqueSource::Value(port));
                        exact_scalar = true;
                    }
                }
            }
            loans.extend(value.deps.iter().cloned());
            match value.kind {
                PayloadKind::Unknown if !exact_scalar => {
                    // This observation has no proof of the particular RHS.
                    // Bound it by readable signature paths of the relevant
                    // layout, rather than treating writable ports as sources.
                    self.unproved_value_sources(ty, &mut sources);
                    if value.deps.is_empty() {
                        sources.dependencies.extend(
                            self.readable_entries()
                                .map(|(port, _)| OpaqueSource::Value(port)),
                        );
                    }
                }
                PayloadKind::Allocation(value) => {
                    if let Some(port) = route {
                        sources.values.push(OpaqueSource::Value(port));
                    }
                    if !seen.insert((ty, value.id)) {
                        continue;
                    }
                    // An exact occurrence takes priority over the physical representative.
                    if route.is_none() {
                        if let Some(&port) = self.entry_allocations.get(&value.id) {
                            sources.values.push(OpaqueSource::Value(port));
                        } else if let Some((root, _)) =
                            self.state.permission_entry_ancestor(value.id, |id| {
                                self.entry_allocations.get(&id).copied()
                            })
                            && let Some(identity) = self.checker.project_type(ty)
                        {
                            sources.values.push(OpaqueSource::Reach(typed::ReachBound {
                                roots: vec![root],
                                region: ReachKind::EntryStructure,
                                types: vec![identity],
                            }));
                        }
                    }
                    let _: Result<(), std::convert::Infallible> = CallField::for_each_child(
                        ty,
                        self.checker.type_environment,
                        |selector, _| {
                            if let Ok((key, child)) = boundary_child(self.transfer, ty, selector) {
                                let cell = CellId::Projected(value.id, key);
                                if selector.is_collapsed() {
                                    pending.extend(
                                        self.state
                                            .retained_family_values(value.id, key)
                                            .map(|(value, _)| (child, value.into_owned(), None)),
                                    );
                                } else {
                                    pending.extend(
                                        boundary_cell_alternatives(
                                            self.state,
                                            cell,
                                            !is_heap(self.checker, child).is_ok_and(|heap| heap),
                                        )
                                        .into_iter()
                                        .map(|value| (child, value, None)),
                                    );
                                }
                            }
                            Ok(())
                        },
                    );
                }
                _ => {}
            }
        }
        let export = self
            .uncovered
            .entry(location)
            .or_insert_with(|| OpaqueExport {
                ty,
                access: typed::PathAccess::default(),
                sources: typed::OpaqueSources::default(),
                loans: Vec::new(),
            });
        if value.is_some_and(
            |value| matches!(value.kind, PayloadKind::Allocation(value) if !value.writable),
        ) {
            export.access.restriction = Some(typed::Permission::ReadOnly);
        }
        export.sources.values.append(&mut sources.values);
        export
            .sources
            .dependencies
            .append(&mut sources.dependencies);
        export.loans.append(&mut loans);
    }

    // Wrapper and cell links are coordinates, not value captures.
    fn binding_port_type(&self, function: &HirFunction, port: PortId) -> Option<TypeId> {
        let formal_type = |formal: usize| self.checker.local_types[&function.params[formal]];
        match &self.entry_ports[port.0 as usize] {
            EntryPort::Wrapper(formal)
            | EntryPort::Immediate(formal)
            | EntryPort::Terminal(formal) => Some(formal_type(*formal)),
            EntryPort::Edge(holder, selector) => {
                let EntryPort::Value { parameter, path } = &self.entry_ports[holder.0 as usize]
                else {
                    return None;
                };
                path.iter()
                    .chain(std::iter::once(selector))
                    .try_fold(formal_type(*parameter), |ty, &field| {
                        field.type_child(ty, self.checker.type_environment)
                    })
            }
            EntryPort::Value { .. } => None,
        }
    }

    fn unproved_value_sources(&self, ty: TypeId, sources: &mut typed::OpaqueSources) {
        let mut pending = vec![ty];
        let mut seen = FxHashSet::default();
        while let Some(target) = pending.pop() {
            if !seen.insert(target) {
                continue;
            }
            // Exact source keys remain usable even for a private nominal type
            // with no stable projected type identity.
            sources
                .values
                .extend(self.readable_entries().filter_map(|(port, source)| {
                    (source == target).then_some(typed::OpaqueSource::Value(port))
                }));
            if let Some(bound) = self.bound(
                ReachKind::EntryStructure,
                self.readable_entries()
                    .filter(|(_, source)| *source != target),
                target,
            ) {
                sources.values.push(typed::OpaqueSource::Reach(bound));
            }
            let _: Result<(), std::convert::Infallible> =
                CallField::for_each_child(target, self.checker.type_environment, |_, child| {
                    pending.push(child);
                    Ok(())
                });
        }
    }

    fn value(
        &mut self,
        value: BoundaryValue<'_>,
        ty: TypeId,
        exact: Option<typed::ExportPort>,
    ) -> Option<typed::ValueRef> {
        use typed::{
            ObjectRef, PathAccess, Permission, ScalarSource, ScalarSourceBound, ValueSource,
        };
        let BoundaryValue {
            value,
            route: entry_route,
        } = value;
        // Native operation edges can use an allocation-shaped carrier for a
        // scalar member. Its endpoint determines the exported storage kind.
        let scalar_endpoint = is_heap(self.checker, ty).is_ok_and(|heap| !heap);
        let (source, restriction) = match value.kind {
            PayloadKind::Unknown if !scalar_endpoint => return None,
            kind if scalar_endpoint => {
                if kind == PayloadKind::Absent {
                    return None;
                }
                let mut scalar_sources: Vec<_> = value
                    .deps
                    .iter()
                    .flat_map(|dep| dep.entries())
                    .filter_map(|&id| self.state.entry_scalar_source(id).map(PortId))
                    .collect();
                if let PayloadKind::Allocation(value) = kind
                    && let Some(port) = self.state.entry_scalar_source(value.id)
                {
                    scalar_sources.push(PortId(port));
                }
                // A computed scalar of another type is not the predecessor's
                // stored value, even if an operation used it as a contributor.
                scalar_sources.retain(|port| {
                    self.entries
                        .iter()
                        .any(|(id, entry)| id == port && entry.ty == Some(ty))
                });
                scalar_sources.sort_unstable();
                scalar_sources.dedup();
                let scalar = match scalar_sources.as_slice() {
                    [] if kind != PayloadKind::Unknown => ScalarSource::Independent,
                    [] => ScalarSource::Unresolved(ScalarSourceBound::Reach(self.value_bound(ty)?)),
                    [port] if kind != PayloadKind::Unknown => ScalarSource::EntryValue(*port),
                    _ => ScalarSource::Unresolved(ScalarSourceBound::Values(scalar_sources)),
                };
                (ValueSource::Scalar(scalar), None)
            }
            PayloadKind::Allocation(value) => {
                let raw_result =
                    matches!(&exact, Some(typed::ExportPort::Result(path)) if path.path.is_empty());
                // Without an unambiguous view, use the physical allocation's entry route.
                let object = if let Some(entry) =
                    entry_route.or_else(|| self.entry_allocations.get(&value.id).copied())
                {
                    ObjectRef::Entry(entry)
                } else {
                    self.allocation(value.id, ty, exact)?
                };
                // A callee-local name is not an immutable caller binding.
                // Raw transport keeps the actual's permission, but a new
                // edge through a shared formal keeps its own restriction.
                let restricted = !raw_result
                    && !value.writable
                    && (matches!(&object, ObjectRef::Entry(_)) || object.is_family());
                (
                    ValueSource::Allocation(object),
                    restricted.then_some(Permission::ReadOnly),
                )
            }
            PayloadKind::Absent | PayloadKind::Scalar | PayloadKind::Unknown => return None,
        };
        Some(typed::ValueRef {
            source,
            access: PathAccess {
                restriction,
                derived_from: None,
            },
            dependencies: Vec::new(),
        })
    }

    fn receiver_loans(&self, loans: &state::DependencySet) -> Vec<typed::ReceiverDependency> {
        use typed::ObjectRef;
        let carries_callback = |port: PortId| {
            self.entries.iter().any(|(entry, capture)| {
                *entry == port
                    && capture.ty.is_some_and(|ty| {
                        matches!(
                            self.checker.type_environment.get(ty),
                            Some(TypeDefinition::Function(_))
                        )
                    })
            })
        };
        let mut dependencies = Vec::new();
        for dep in loans {
            match dep {
                state::ReceiverDependency::Selection(cell) => {
                    let mut found = false;
                    for (port, entry) in self.entries {
                        if entry
                            .address
                            .as_ref()
                            .is_some_and(|address| address.cells().contains(cell))
                        {
                            dependencies.push(typed::ReceiverDependency::Selection(*port));
                            found = true;
                        }
                    }
                    if let Some((object, selector)) = self.retained_cells.get(cell) {
                        dependencies.push(typed::ReceiverDependency::SelectionRetained(
                            object.clone(),
                            *selector,
                        ));
                        found = true;
                    }
                    // A non-entry local cannot be replaced by a caller. An
                    // unrepresented entry projection still needs conservative protection.
                    if !found
                        && matches!(cell, CellId::Projected(holder, _) if self.entry_allocations.contains_key(holder))
                    {
                        dependencies.push(typed::ReceiverDependency::SelectionUnknown);
                    }
                    continue;
                }
                state::ReceiverDependency::SelectionUnknown => {
                    dependencies.push(typed::ReceiverDependency::SelectionUnknown);
                    continue;
                }
                state::ReceiverDependency::Lookup { .. }
                | state::ReceiverDependency::Graph { .. } => {}
            }
            let (graph, partial) = match dep {
                state::ReceiverDependency::Graph { coverage, .. } => {
                    (true, *coverage == state::Coverage::Partial)
                }
                _ => (false, false),
            };
            let mut receivers = Vec::new();
            // A callee-local capture protects whatever it reaches, which the caller must learn.
            let reached = if graph {
                self.state.alloc_readable_closure(dep.entries())
            } else {
                Vec::new()
            };
            for &id in dep.entries().iter().chain(&reached) {
                if let Some(port) = self.state.entry_scalar_source(id) {
                    // Only a callback can lead from a scalar formal to another allocation.
                    if carries_callback(PortId(port)) {
                        dependencies.push(typed::ReceiverDependency::Carried(PortId(port)));
                    }
                    continue;
                }
                let shares_view = |entry: &EntryCapture| {
                    entry.value.values.iter().any(|value| {
                        self.state
                            .alloc_paths_share_view(&[value.id], &[], &[id], &[])
                    })
                };
                if let Some(&port) = self.entry_allocations.get(&id) {
                    receivers.push(ObjectRef::Entry(port));
                } else if let Some(receiver) = self.retained.get(&id) {
                    receivers.push(receiver.clone());
                } else if graph {
                    // The whole formal bounds every allocation under it.
                    let ancestor = self
                        .state
                        .permission_entry_ancestor(id, |id| self.entry_allocations.get(&id));
                    receivers.extend(ancestor.map(|(&port, _)| ObjectRef::Entry(port)));
                    receivers.extend(
                        self.entries
                            .iter()
                            .filter(|(_, entry)| shares_view(entry))
                            .map(|(port, _)| ObjectRef::Entry(*port)),
                    );
                } else if let Some(bound) = self.entries.iter().find_map(|(port, entry)| {
                    shares_view(entry)
                        .then(|| {
                            let ty = entry.ty?;
                            self.bound(ReachKind::EntryStructure, [(*port, ty)], ty)
                        })
                        .flatten()
                }) {
                    dependencies.push(typed::ReceiverDependency::Unresolved(bound));
                }
            }
            if partial {
                receivers.extend(
                    self.entries
                        .iter()
                        .filter(|(_, entry)| !entry.value.values.is_empty())
                        .map(|(port, _)| ObjectRef::Entry(*port)),
                );
            }
            receivers.sort_unstable();
            receivers.dedup();
            if !receivers.is_empty() {
                dependencies.push(if graph {
                    typed::ReceiverDependency::Graph(receivers)
                } else {
                    typed::ReceiverDependency::Known(receivers)
                });
            }
        }
        dependencies.sort_unstable();
        dependencies.dedup();
        dependencies
    }

    fn allocation(
        &mut self,
        id: AllocId,
        ty: TypeId,
        exact: Option<typed::ExportPort>,
    ) -> Option<typed::ObjectRef> {
        use typed::{CellPort, FamilyPort, ObjectRef, StorageKind};
        if let Some(object) = self.retained.get(&id) {
            return Some(object.clone());
        }
        let identity = self.checker.project_type(ty)?;
        let (object, witness) = match exact {
            Some(anchor)
                if self.state.is_routed_call_family(id)
                    || export_selectors(&anchor)
                        .iter()
                        .any(|selector| selector.is_collapsed()) =>
            {
                // Keep edits below distinct output routes separate even when
                // their allocations share a nonsingleton type-family backing.
                (ObjectRef::RoutedFamily(anchor, identity), None)
            }
            Some(anchor) if self.state.alloc_exact_at_boundary(id, self.acyclic) => {
                (ObjectRef::Exact(anchor), Some(identity))
            }
            _ => (ObjectRef::Family(StorageKind::Allocation, identity), None),
        };
        self.retained.insert(id, object.clone());
        self.post.retained.push((object.clone(), witness));
        let mut children = Vec::new();
        let _: Result<(), std::convert::Infallible> =
            CallField::for_each_child(ty, self.checker.type_environment, |selector, child| {
                if let Ok((key, _)) = boundary_child(self.transfer, ty, selector) {
                    children.push((selector, key, child));
                }
                Ok(())
            });
        let state = self.state;
        for (selector, key, child) in children {
            let cell = state::allocation_layer::identity::CellId::Projected(id, key);
            self.retained_cells.insert(cell, (object.clone(), selector));
            let values = state.value_cell(cell);
            let group = state.retained_edge_group(id, key);
            if group.is_empty() && values.is_empty() && !state.family_was_reset(id, key) {
                if let Some(id) = state.interned_child(id, key)
                    && is_heap(self.checker, child).is_ok_and(|heap| heap)
                {
                    self.untouched.push(UntouchedPart {
                        holder: object.clone(),
                        selector,
                        cell,
                        id,
                        ty: child,
                    });
                }
                continue;
            }
            if selector.is_collapsed() {
                let family = FamilyPort {
                    receiver: object.clone(),
                    selector,
                };
                let mut encoded = EncodedFamily::default();
                let projected = extend_export(&object, selector);
                let location = (child, &family);
                for (value, once) in state.retained_family_values(id, key) {
                    self.encode_family_member(
                        location,
                        projected.clone(),
                        cell,
                        (&value, once),
                        &mut encoded,
                    );
                }
                let EncodedFamily { members, loans } = encoded;
                self.record_family_loans(loans);
                if object.is_family() {
                    if !members.is_empty() {
                        self.post
                            .families
                            .push((family, typed::FamilyPost::Extend(members)));
                    }
                } else {
                    self.post
                        .families
                        .push((family, typed::FamilyPost::ReplaceAll(members)));
                }
            } else {
                let target = CellPort::Edge(object.clone(), selector);
                let fallback;
                let write_values = if values.is_empty() {
                    fallback = group
                        .iter()
                        .map(|edge| edge.value_alternative())
                        .collect::<Vec<_>>();
                    fallback.as_slice()
                } else {
                    values
                };
                if !write_values.is_empty() {
                    let projected = extend_export(&object, selector);
                    let entry_views = self.entry_views;
                    let captured = self.encode_cell_alternatives(
                        child,
                        &target,
                        projected,
                        entry_views.cell_values(state, cell, write_values),
                    );
                    if !captured.is_empty() {
                        let post = typed::CellPost::retained_contents(&object, captured);
                        self.post.cells.push((target, post));
                    }
                }
            }
        }
        Some(object)
    }

    /// Name each untouched part of a new value that this exit also reaches or lends another way.
    ///
    /// WHY: the caller only learns that a copy and its part are one value when both name it. Only
    ///      the finished export knows that, because outputs come in any order. A part that merely
    ///      has an id is left out, since another path may have interned it.
    fn name_shared_parts(&mut self) {
        while !self.untouched.is_empty() {
            let lent = (self.loans.iter().map(|(_, loans)| loans))
                .chain(self.uncovered.values().map(|export| &export.loans))
                .flat_map(state::named_allocations)
                .collect();
            let (shared, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.untouched)
                .into_iter()
                .partition(|part| self.needs_name(part.id, part.ty, &lent));
            self.untouched = rest;
            if shared.is_empty() {
                return;
            }
            for part in shared {
                self.name_part(part);
            }
        }
    }

    fn needs_name(&self, id: AllocId, ty: TypeId, lent: &FxHashSet<AllocId>) -> bool {
        if self.retained.contains_key(&id)
            || lent.contains(&id)
            || self.state.has_retained_facts(id)
        {
            return true;
        }
        let mut is_needed = false;
        let _: Result<(), std::convert::Infallible> =
            CallField::for_each_child(ty, self.checker.type_environment, |selector, child| {
                is_needed = is_needed
                    || boundary_child(self.transfer, ty, selector).is_ok_and(|(key, _)| {
                        self.state
                            .interned_child(id, key)
                            .is_some_and(|id| self.needs_name(id, child, lent))
                    });
                Ok(())
            });
        is_needed
    }

    fn name_part(&mut self, part: UntouchedPart) {
        let UntouchedPart {
            holder,
            selector,
            cell,
            id,
            ty,
        } = part;
        let value = ValueAlt::plain(PayloadKind::Allocation(state::StoredValue {
            id,
            writable: true,
        }));
        let path = extend_export(&holder, selector);
        if selector.is_collapsed() {
            let family = typed::FamilyPort {
                receiver: holder,
                selector,
            };
            let mut encoded = EncodedFamily::default();
            self.encode_family_member((ty, &family), path, cell, (&value, false), &mut encoded);
            let post = if family.receiver.is_family() {
                typed::FamilyPost::Extend(encoded.members)
            } else {
                typed::FamilyPost::ReplaceAll(encoded.members)
            };
            self.post.families.push((family, post));
        } else {
            let target = typed::CellPort::Edge(holder.clone(), selector);
            let entry_views = self.entry_views;
            let captured = self.encode_cell_alternatives(
                ty,
                &target,
                path,
                entry_views.cell_values(self.state, cell, std::slice::from_ref(&value)),
            );
            let post = typed::CellPost::retained_contents(&holder, captured);
            self.post.cells.push((target, post));
        }
    }

    fn export_entry_family(
        &mut self,
        entry_state: &BorrowState,
        entry: &EntryCapture,
        holder: PortId,
        selector: CallField,
        field: state::allocation_layer::identity::FieldKey,
        ty: TypeId,
    ) {
        use typed::{FamilyPort, FamilyPost, ObjectRef};
        let state = self.state;
        let target = FamilyPort {
            receiver: ObjectRef::Entry(holder),
            selector,
        };
        let mut encoded = EncodedFamily::default();
        let mut replace = entry.value.values.len() == 1;
        for value in &entry.value.values {
            if !value.writable {
                replace = false;
                continue;
            }
            let reset = state.family_was_reset(value.id, field);
            replace &= reset;
            let previous = if reset {
                FxHashSet::default()
            } else {
                entry_state
                    .retained_family_values(value.id, field)
                    .collect()
            };
            for (member, once) in state.retained_family_values(value.id, field) {
                if previous.contains(&(Cow::Borrowed(member.as_ref()), once)) {
                    continue;
                }
                let projected = match &self.entry_ports[holder.0 as usize] {
                    EntryPort::Value { parameter, path } => Some(extend_export_port(
                        typed::ExportPort::Cell(CallParameterPath {
                            index: *parameter,
                            path: path.to_vec(),
                        }),
                        selector,
                    )),
                    _ => None,
                };
                let cell = CellId::Projected(value.id, field);
                self.encode_family_member(
                    (ty, &target),
                    projected,
                    cell,
                    (&member, once),
                    &mut encoded,
                );
            }
        }
        let EncodedFamily { members, loans } = encoded;
        self.record_family_loans(loans);
        if replace {
            self.post
                .families
                .push((target, FamilyPost::ReplaceAll(members)));
        } else if !members.is_empty() {
            self.post
                .families
                .push((target, FamilyPost::Extend(members)));
        }
    }

    fn encode_cell_alternatives<'value>(
        &mut self,
        ty: TypeId,
        target: &typed::CellPort,
        path: Option<typed::ExportPort>,
        values: impl Iterator<Item = BoundaryValue<'value>>,
    ) -> Vec<Option<typed::ValueRef>> {
        let mut encoded = Vec::with_capacity(values.size_hint().0);
        let mut loans = Vec::new();
        for observed in values {
            let value = observed.value;
            let descriptor = self.value(observed, ty, path.clone());
            if descriptor.is_none() && value.kind != PayloadKind::Absent {
                self.uncovered_value(typed::OutputPort::Cell(target.clone()), ty, Some(observed));
            } else {
                if descriptor.is_some() && !value.deps.is_empty() {
                    loans.push((encoded.len(), value.deps.clone()));
                }
                encoded.push(descriptor);
            }
        }
        self.record_cell_loans(loans);
        encoded
    }

    fn encode_family_member(
        &mut self,
        (ty, target): (TypeId, &typed::FamilyPort),
        path: Option<typed::ExportPort>,
        cell: CellId,
        (value, once): (&ValueAlt, bool),
        encoded: &mut EncodedFamily,
    ) {
        let observed = BoundaryValue {
            value,
            route: self.entry_views.cell_route(self.state, cell, value),
        };
        if let Some(descriptor) = self.value(observed, ty, path) {
            if !value.deps.is_empty() {
                encoded
                    .loans
                    .push((encoded.members.len(), value.deps.clone()));
            }
            let occurrence = if once {
                typed::Occurrence::AtMostOnce
            } else {
                typed::Occurrence::MaybeMany
            };
            encoded.members.push((descriptor, occurrence));
        } else {
            self.uncovered_value(
                typed::OutputPort::Family(target.clone()),
                ty,
                Some(observed),
            );
        }
    }

    fn record_cell_loans(&mut self, loans: Vec<(usize, state::DependencySet)>) {
        let cell = self.post.cells.len();
        self.loans.extend(
            loans
                .into_iter()
                .map(|(value, deps)| (LoanValue::Cell(cell, value), deps)),
        );
    }

    fn record_family_loans(&mut self, loans: Vec<(usize, state::DependencySet)>) {
        let family = self.post.families.len();
        self.loans.extend(
            loans
                .into_iter()
                .map(|(member, deps)| (LoanValue::Family(family, member), deps)),
        );
    }

    pub(super) fn finish(mut self) -> typed::Post {
        self.name_shared_parts();
        // A scalar can precede the output that gives its receiver a name.
        // Resolve loans against the complete exported graph before sorting rows.
        for (at, loans) in std::mem::take(&mut self.loans) {
            let dependencies = self.receiver_loans(&loans);
            let value = match at {
                LoanValue::Result(index) => &mut self.post.results[index].1,
                LoanValue::Cell(row, index) => {
                    let (typed::CellPost::Replace(values) | typed::CellPost::WeakJoin(values)) =
                        &mut self.post.cells[row].1;
                    values[index].as_mut().expect("loans name a present value")
                }
                LoanValue::Family(row, index) => {
                    let (typed::FamilyPost::ReplaceAll(members)
                    | typed::FamilyPost::Extend(members)) = &mut self.post.families[row].1;
                    &mut members[index].0
                }
            };
            value.dependencies = dependencies;
        }
        self.post.retained.sort_unstable();
        self.post.retained.dedup();
        self.post
            .bindings
            .sort_unstable_by(|left, right| left.0.cmp(&right.0));
        self.post
            .cells
            .sort_unstable_by(|left, right| left.0.cmp(&right.0));
        self.post
            .cells
            .dedup_by(|(target, edit), (previous_target, previous)| {
                if target != previous_target {
                    return false;
                }
                let (typed::CellPost::Replace(incoming) | typed::CellPost::WeakJoin(incoming)) =
                    edit;
                let (typed::CellPost::Replace(values) | typed::CellPost::WeakJoin(values)) =
                    previous;
                values.append(incoming);
                true
            });
        for (_, edit) in &mut self.post.cells {
            let (typed::CellPost::Replace(values) | typed::CellPost::WeakJoin(values)) = edit;
            values.sort_unstable();
            values.dedup();
        }
        self.post
            .families
            .sort_unstable_by(|left, right| left.0.cmp(&right.0));
        self.post.families.dedup_by(|(target, edit), (previous_target, previous)| {
            if target != previous_target {
                return false;
            }
            let (typed::FamilyPost::ReplaceAll(incoming) | typed::FamilyPost::Extend(incoming)) = edit;
            let (typed::FamilyPost::ReplaceAll(members) | typed::FamilyPost::Extend(members)) = previous;
            members.append(incoming);
            true
        });
        for (_, edit) in &mut self.post.families {
            let (typed::FamilyPost::ReplaceAll(values) | typed::FamilyPost::Extend(values)) = edit;
            values.sort_unstable();
            values.dedup_by(|(member, _), (previous, previous_occurrence)| {
                if member != previous {
                    return false;
                }
                // Distinct live insertions can quotient to the same member.
                *previous_occurrence = typed::Occurrence::MaybeMany;
                true
            });
        }
        self.post.results.sort_unstable_by_key(|(slot, _)| *slot);
        let count = self.uncovered.len();
        if count != 0 {
            let mut clauses = Vec::with_capacity(count);
            for (location, mut export) in std::mem::take(&mut self.uncovered) {
                let bound = match &location {
                    typed::OutputPort::Cell(typed::CellPort::Terminal(port)) if count == 1 => {
                        self.bound(ReachKind::Cell, [(*port, export.ty)], export.ty)
                    }
                    _ => None,
                };
                // The bound above was constructed for this exact terminal, with one type.
                let destination = match bound {
                    Some(bound) => typed::OpaqueDestination::WritableReach(bound),
                    None => typed::OpaqueDestination::Location(location),
                };
                export.sources.values.sort_unstable();
                export.sources.values.dedup();
                export.sources.links.sort_unstable();
                export.sources.links.dedup();
                export.sources.dependencies.sort_unstable();
                export.sources.dependencies.dedup();
                export.sources.loans = self.receiver_loans(&export.loans);
                clauses.push(typed::OpaqueClause {
                    destination,
                    access: export.access,
                    sources: export.sources,
                });
            }
            self.post.coverage = typed::Coverage::Unresolved(clauses);
        }
        self.post
    }
}

fn extend_export(object: &typed::ObjectRef, selector: CallField) -> Option<typed::ExportPort> {
    match object {
        typed::ObjectRef::Exact(anchor) | typed::ObjectRef::RoutedFamily(anchor, _) => {
            Some(extend_export_port(anchor.clone(), selector))
        }
        _ => None,
    }
}

fn export_selectors(export: &typed::ExportPort) -> &[CallField] {
    match export {
        typed::ExportPort::Result(path) => &path.path,
        typed::ExportPort::Cell(path) | typed::ExportPort::RetainedSlot(path) => &path.path,
        typed::ExportPort::Binding(_) | typed::ExportPort::PrivateTerminal(_) => &[],
    }
}

fn extend_export_port(mut export: typed::ExportPort, selector: CallField) -> typed::ExportPort {
    // Below the finite element/key quotient the type key identifies the
    // descendant family; forwarding must not append another route segment.
    if !export_selectors(&export)
        .iter()
        .any(|selector| selector.is_collapsed())
    {
        match &mut export {
            typed::ExportPort::Cell(path) | typed::ExportPort::RetainedSlot(path) => {
                path.path.push(selector);
            }
            typed::ExportPort::Result(path) => path.path.push(selector),
            typed::ExportPort::Binding(_) | typed::ExportPort::PrivateTerminal(_) => {}
        }
    }
    export
}

pub(super) fn boundary_value_alternatives(
    captured: CapturedValue,
    scalar: bool,
) -> (Vec<ValueAlt>, Vec<AllocId>) {
    let CapturedValue {
        values,
        views,
        alternatives,
    } = captured;
    let values = if !alternatives.is_empty() {
        alternatives
    } else if scalar {
        vec![ValueAlt::plain(PayloadKind::Scalar)]
    } else {
        values
            .into_iter()
            .map(|value| ValueAlt::plain(PayloadKind::Allocation(value)))
            .collect()
    };
    (values, views)
}

pub(super) struct BoundaryResult {
    pub(super) slot: usize,
    pub(super) ty: TypeId,
    pub(super) choice: Option<BoundaryChoice>,
    pub(super) values: Vec<ValueAlt>,
    pub(super) views: Vec<AllocId>,
    pub(super) scalar_sources: InlineVec<(usize, usize)>,
}

#[derive(Clone, Copy)]
pub(super) enum BoundaryWitness<'a> {
    Value(&'a ValueAlt),
    ScalarCell(usize),
}

impl BoundaryWitness<'_> {
    fn matches(self, other: Self) -> bool {
        match (self, other) {
            (Self::ScalarCell(a), Self::ScalarCell(b)) => a == b,
            (Self::Value(a), Self::Value(b)) => match (a.kind, b.kind) {
                (PayloadKind::Allocation(a), PayloadKind::Allocation(b)) => a.id == b.id,
                _ => a == b,
            },
            _ => false,
        }
    }
}

/// Identify the stored row before the load acquires its occurrence-local
/// route loans. A loaded alternative may have more than one such preimage.
pub(super) fn scalar_boundary_sources(
    state: &BorrowState,
    address: &state::allocation_layer::places::AddressSet,
    values: &[ValueAlt],
) -> InlineVec<(usize, usize)> {
    let cell = address
        .definite()
        .expect("boundary scalar is a definite load");
    let sources = state.value_cell(cell);
    if sources.len() < 2 {
        return InlineVec::Empty;
    }
    let mut reads = InlineVec::Empty;
    for (read, observed) in values.iter().enumerate() {
        let before = reads.len();
        for source in state.scalar_cell_preimages(cell, address, observed) {
            reads.push((read, source));
        }
        if reads.len() == before {
            // A local observation distinct from the exact cell is not proof
            // that this alternative came from any one of its stored rows.
            return InlineVec::Empty;
        }
    }
    reads
}

pub(super) fn visit_boundary_rows<'a, 'hir, 'results>(
    mut export: BoundaryExport<'a, 'hir>,
    mut results: &'results [BoundaryResult],
    chosen: &mut InlineVec<(BoundaryChoice, BoundaryWitness<'results>)>,
    visit: &mut impl FnMut(
        BoundaryExport<'a, 'hir>,
        &[(BoundaryChoice, BoundaryWitness<'results>)],
    ) -> Result<(), BorrowCheckError>,
) -> Result<(), BorrowCheckError> {
    while let Some((result, rest)) = results.split_first() {
        results = rest;
        let routed_value = |value| BoundaryValue {
            value,
            route: export
                .entry_views
                .route(export.state, value, result.views.iter().copied()),
        };
        if result.scalar_sources.is_empty() {
            match result.values.as_slice() {
                [] => {
                    export.uncovered_value(typed::OutputPort::Result(result.slot), result.ty, None)
                }
                [value] => {
                    let value = routed_value(value);
                    export.result(result.slot, result.ty, value);
                }
                _ => {}
            }
            if result.values.len() < 2 {
                continue;
            }
        }
        let choice = result.choice.expect("a varying result has a capture key");
        let previous = chosen
            .iter()
            .find_map(|&(key, value)| (choice == key).then_some(value));
        let values = if result.scalar_sources.is_empty() {
            result.values.as_slice()
        } else {
            &[]
        };
        let alternatives = values
            .iter()
            .map(|value| (routed_value(value), BoundaryWitness::Value(value)))
            .chain(result.scalar_sources.iter().map(|&(read, source)| {
                (
                    routed_value(&result.values[read]),
                    BoundaryWitness::ScalarCell(source),
                )
            }));
        for (value, witness) in alternatives {
            if previous.is_some_and(|previous| !previous.matches(witness)) {
                continue;
            }
            let mut row = export.clone();
            row.result(result.slot, result.ty, value);
            chosen.push((choice, witness));
            visit_boundary_rows(row, rest, chosen, visit)?;
            chosen.pop();
        }
        return Ok(());
    }
    visit(export, chosen)
}

fn boundary_cell_alternatives(
    state: &BorrowState,
    cell: state::allocation_layer::identity::CellId,
    scalar: bool,
) -> Vec<ValueAlt> {
    use state::allocation_layer::identity::CellId;
    let explicit = state.value_cell(cell);
    if !explicit.is_empty() {
        return explicit.to_vec();
    }
    match cell {
        CellId::Slot(wrapper) => {
            if let Some(values) = state.retained_slot_payload(wrapper, !scalar) {
                return values.map(ValueAlt::plain).collect();
            }
        }
        CellId::Projected(holder, selector) => {
            if let Some(edges) = state
                .retained_edge_groups(holder)
                .find(|edges| edges[0].key == selector)
            {
                // A scalar field is populated even when its edge denotes no
                // allocation; a collection member can actually be absent.
                let scalar_field = scalar
                    && matches!(
                        selector,
                        state::allocation_layer::identity::FieldKey::Field(_)
                    );
                return edges
                    .iter()
                    .map(|edge| {
                        let value = edge.value_alternative();
                        if scalar_field && value.kind == PayloadKind::Absent {
                            ValueAlt::plain(PayloadKind::Scalar)
                        } else {
                            value
                        }
                    })
                    .collect();
            }
        }
    }
    if scalar {
        vec![ValueAlt::plain(PayloadKind::Scalar)]
    } else {
        Vec::new()
    }
}

impl SparseFunction {
    fn export_entry_binding(
        &self,
        port: PortId,
        function: &HirFunction,
        support: &ProjectedSupport<'_>,
        entry: &BorrowState,
        export: &mut BoundaryExport<'_, '_>,
        after: BoundaryBinding<'_>,
    ) -> Result<(), BorrowCheckError> {
        use state::{
            allocation_layer::bindings::BindingTarget,
            allocation_layer::identity::{CellId, WrapperId},
        };
        use typed::{
            BindingPost, CellPort, Derivation, ObjectRef, OutputPort, PathAccess, Permission,
            RetainedRoute,
        };
        let EntryPort::Wrapper(parameter) = self.ports[port.0 as usize] else {
            unreachable!("binding export requires an entry wrapper")
        };
        let wrapper = WrapperId::current(support.local_indices[&function.params[parameter]]);
        if entry.boundary_binding(wrapper) == after {
            return Ok(());
        }
        let ty = export.checker.local_types[&function.params[parameter]];
        let partial = after.coverage == state::Coverage::Partial;
        let owner = ObjectRef::Entry(port);
        let source_wrapper = |wrapper| {
            let direct = function
                .params
                .iter()
                .enumerate()
                .find_map(|(parameter, local)| {
                    support
                        .local_indices
                        .get(local)
                        .is_some_and(|&i| WrapperId::current(i) == wrapper)
                        .then_some(parameter)
                });
            let mut source = direct.map(EntryPort::Wrapper);
            if source.is_none() {
                source = function
                    .params
                    .iter()
                    .enumerate()
                    .find_map(|(parameter, local)| {
                        let index = *support.local_indices.get(local)?;
                        entry
                            .boundary_binding(WrapperId::current(index))
                            .alternatives
                            .iter()
                            .any(|alt| alt.target == BindingTarget::Link(wrapper))
                            .then_some(EntryPort::Immediate(parameter))
                    });
            }
            self.ports
                .iter()
                .position(|p| Some(p) == source.as_ref())
                .map(|i| PortId(i as u32))
        };
        let edge = |export: &BoundaryExport<'_, '_>, holder, key| {
            let source = *export.entry_allocations.get(&holder)?;
            let EntryPort::Value { parameter, path } = self.ports.get(source.0 as usize)? else {
                return None;
            };
            let mut ty = export.checker.local_types[&function.params[*parameter]];
            for &selector in path {
                ty = selector.type_child(ty, export.checker.type_environment)?;
            }
            let mut field = None;
            let _: Result<(), std::convert::Infallible> =
                CallField::for_each_child(ty, export.checker.type_environment, |selector, _| {
                    if boundary_child(export.transfer, ty, selector).is_ok_and(|(k, _)| k == key)
                        && !selector.is_collapsed()
                    {
                        field = Some(selector);
                    }
                    Ok(())
                });
            Some(CellPort::Edge(ObjectRef::Entry(source), field?))
        };
        let projected_terminal = |holder, key| {
            function
                .params
                .iter()
                .enumerate()
                .find_map(|(parameter, local)| {
                    let index = *support.local_indices.get(local)?;
                    entry
                        .resolve_cells(index)
                        .cells()
                        .contains(&CellId::Projected(holder, key))
                        .then_some(())?;
                    self.ports
                        .iter()
                        .position(|port| *port == EntryPort::Terminal(parameter))
                        .map(|port| PortId(port as u32))
                })
        };
        let route_loans = || {
            after
                .routes
                .iter()
                .flat_map(|(_, loans)| loans.iter().cloned())
                .collect()
        };
        let edit = (|| {
            if partial {
                return None;
            }
            let [after] = after.alternatives else {
                return None;
            };
            let route = RetainedRoute {
                access: PathAccess {
                    restriction: Some(if after.writable {
                        Permission::Writable
                    } else {
                        Permission::ReadOnly
                    }),
                    derived_from: after
                        .origin
                        .and_then(|origin| source_wrapper(origin.wrapper))
                        .map(Derivation::Entry),
                },
                dependencies: export.receiver_loans(&route_loans()),
            };
            Some(match after.target {
                BindingTarget::OwnSlot => BindingPost::OwnSlot,
                BindingTarget::Link(source) => {
                    let mut route = route;
                    let source = if let Some(port) = source_wrapper(source) {
                        ObjectRef::Entry(port)
                    } else {
                        let [binding] = export.state.boundary_binding(source).alternatives else {
                            return None;
                        };
                        if binding.target != BindingTarget::OwnSlot {
                            return None;
                        }
                        let identity = export.checker.project_type(ty)?;
                        let export_port = if source.is_singleton()
                            && source == WrapperId::current(source.local)
                        {
                            typed::ExportPort::Binding(parameter)
                        } else {
                            typed::ExportPort::PrivateTerminal(parameter)
                        };
                        let source_ref = ObjectRef::Exact(export_port);
                        let slot = typed::ExportPort::RetainedSlot(CallParameterPath {
                            index: parameter,
                            path: Vec::new(),
                        });
                        let values = boundary_cell_alternatives(
                            export.state,
                            CellId::Slot(source),
                            !is_heap(export.checker, ty).ok()?,
                        );
                        if values.is_empty() {
                            return None;
                        }
                        let mut contents = Vec::new();
                        let mut loans = Vec::new();
                        let views = export.entry_views;
                        for observed in
                            views.cell_values(export.state, CellId::Slot(source), &values)
                        {
                            let value = observed.value;
                            if let Some(descriptor) = export.value(observed, ty, Some(slot.clone()))
                            {
                                if !value.deps.is_empty() {
                                    loans.push((contents.len(), value.deps.clone()));
                                }
                                contents.push(Some(descriptor));
                            } else if value.kind == PayloadKind::Absent {
                                contents.push(None);
                            } else {
                                return None;
                            }
                        }
                        export
                            .post
                            .retained
                            .push((source_ref.clone(), Some(identity)));
                        export
                            .post
                            .bindings
                            .push((source_ref.clone(), BindingPost::OwnSlot));
                        export.record_cell_loans(loans);
                        export.post.cells.push((
                            CellPort::Slot(source_ref.clone()),
                            typed::CellPost::Replace(contents),
                        ));
                        route.access.derived_from =
                            Some(Derivation::Retained(source_ref.clone().into()));
                        source_ref
                    };
                    BindingPost::Link(source, route)
                }
                BindingTarget::Projected(holder, key) => {
                    let cell = edge(export, holder, key)
                        .or_else(|| projected_terminal(holder, key).map(CellPort::Terminal))?;
                    BindingPost::Projected(cell, route)
                }
            })
        })();
        if let Some(edit) = edit {
            export.post.bindings.push((owner, edit));
        } else {
            // An uncertain edit keeps whatever the caller's binding already named, with its own
            // access, so only new targets are links. Repeating an old one would lose its access.
            let before = entry.boundary_binding(wrapper).alternatives;
            let mut links = Vec::new();
            for alternative in after
                .alternatives
                .iter()
                .filter(|alternative| !before.contains(alternative))
            {
                let source = match alternative.target {
                    BindingTarget::OwnSlot => continue,
                    BindingTarget::Link(source) => source_wrapper(source),
                    BindingTarget::Projected(holder, field) => {
                        let entry_edge = match edge(export, holder, field) {
                            Some(CellPort::Edge(ObjectRef::Entry(holder), selector)) => {
                                Some(EntryPort::Edge(holder, selector))
                            }
                            _ => None,
                        };
                        entry_edge
                            .and_then(|entry_edge| {
                                self.ports.iter().position(|port| *port == entry_edge)
                            })
                            .map(|index| PortId(index as u32))
                            .or_else(|| projected_terminal(holder, field))
                    }
                };
                if let Some(source) = source {
                    links.push(source);
                } else if partial {
                    return Err(export
                        .checker
                        .diagnostics
                        .internal_error("Partial binding has no entry route for a known link"));
                }
            }
            if partial {
                // An incomplete actual can hide more links than the replay enumerated.
                // Bound those links by the support's structural ports, not its value seed.
                let candidates = &self.ports_by_support[support.support.0 as usize];
                let bounds = candidates.iter().copied().filter(|candidate| {
                    if *candidate == port {
                        return false;
                    }
                    export.binding_port_type(function, *candidate) == Some(ty)
                });
                let known = links.len();
                links.extend(bounds);
                if links.len() == known {
                    return Err(export
                        .checker
                        .diagnostics
                        .internal_error("Partial binding has no declaration-admitted link bound"));
                }
            }
            export.uncovered.insert(
                OutputPort::Binding(owner),
                OpaqueExport {
                    ty,
                    access: PathAccess::default(),
                    sources: typed::OpaqueSources {
                        links,
                        ..Default::default()
                    },
                    loans: route_loans(),
                },
            );
        }
        Ok(())
    }

    pub(super) fn export_entry_cells(
        &self,
        function: &HirFunction,
        support: &ProjectedSupport<'_>,
        entry_state: &BorrowState,
        entries: &[(PortId, EntryCapture)],
        export: &mut BoundaryExport<'_, '_>,
        choices: &[(BoundaryChoice, BoundaryWitness<'_>)],
    ) -> Result<(), BorrowCheckError> {
        use typed::{CellPort, ExportPort, ObjectRef};
        let ports = self
            .ports_by_support
            .get(support.support.0 as usize)
            .map_or(&[][..], Vec::as_slice);
        let mut emitted = BTreeSet::new();
        let may_alias = export.facts.allocation_members().next().is_some();
        for &port in ports {
            let (ty, target, cells, path) = match self.ports[port.0 as usize] {
                EntryPort::Wrapper(parameter) => {
                    let index = support.local_indices[&function.params[parameter]];
                    let wrapper = WrapperId::current(index);
                    if support.mutable[index] {
                        let after = export.state.boundary_binding(wrapper);
                        self.export_entry_binding(
                            port,
                            function,
                            support,
                            entry_state,
                            export,
                            after,
                        )?;
                    }
                    continue;
                }
                EntryPort::Terminal(parameter) => {
                    let local = function.params[parameter];
                    let index = support.local_indices[&local];
                    if !support.mutable[index] {
                        continue;
                    }
                    (
                        export.checker.local_types[&local],
                        CellPort::Terminal(port),
                        entry_state.resolve_cells(index).cells().to_vec(),
                        Some(ExportPort::Cell(CallParameterPath {
                            index: parameter,
                            path: Vec::new(),
                        })),
                    )
                }
                EntryPort::Edge(holder, selector) => {
                    let Some(entry) = entries
                        .binary_search_by_key(&holder, |(port, _)| *port)
                        .ok()
                        .map(|i| &entries[i].1)
                    else {
                        continue;
                    };
                    if entry.writable == Some(false) || entry.value.values.is_empty() {
                        continue;
                    }
                    let (field, ty) = boundary_child(export.transfer, entry.ty.unwrap(), selector)?;
                    // Two names for one allocation share the post of its first writable name.
                    let name = |port| export.facts.representative(IdentityKind::Allocation, port);
                    let allocation = name(holder);
                    let holder = if may_alias {
                        entries
                            .iter()
                            .find(|(port, entry)| {
                                entry.writable != Some(false) && name(*port) == allocation
                            })
                            .map_or(holder, |(port, _)| *port)
                    } else {
                        holder
                    };
                    if selector.is_collapsed() {
                        if let [member] = entry.value.values.as_slice()
                            && !emitted.insert(CellId::Projected(member.id, field))
                        {
                            continue;
                        }
                        export.export_entry_family(entry_state, entry, holder, selector, field, ty);
                        continue;
                    }
                    let cells = entry
                        .value
                        .values
                        .iter()
                        .map(|value| CellId::Projected(value.id, field))
                        .collect();
                    let path = match &self.ports[holder.0 as usize] {
                        EntryPort::Value { parameter, path } => {
                            Some(ExportPort::Cell(CallParameterPath {
                                index: *parameter,
                                path: path.iter().copied().chain([selector]).collect(),
                            }))
                        }
                        _ => None,
                    };
                    (
                        ty,
                        CellPort::Edge(ObjectRef::Entry(holder), selector),
                        cells,
                        path,
                    )
                }
                _ => continue,
            };
            let scalar = !is_heap(export.checker, ty)?;
            let mut changed = false;
            let mut output = Vec::new();
            let entry_views = export.entry_views;
            let entry_allocations = export.entry_allocations;
            let state = export.state;
            for &cell in &cells {
                let previous = boundary_cell_alternatives(entry_state, cell, scalar);
                let mut next = boundary_cell_alternatives(state, cell, scalar);
                changed |= next != previous;
                let selected = choices
                    .iter()
                    .find(|(choice, _)| *choice == BoundaryChoice::Cell(cell))
                    .map(|(_, witness)| witness);
                if let Some(selected) = selected {
                    match selected {
                        BoundaryWitness::ScalarCell(index) => {
                            let value = next.swap_remove(*index);
                            next.clear();
                            next.push(value);
                        }
                        BoundaryWitness::Value(_) => {
                            next.retain(|value| selected.matches(BoundaryWitness::Value(value)))
                        }
                    }
                }
                output.extend(next.into_iter().map(|value| {
                    let route = entry_views.cell_route(state, cell, &value);
                    // An entry occurrence can change even when the allocation
                    // and its loans are unchanged. Require proof of the new route.
                    if !changed
                        && let Some(route) = route
                        && let PayloadKind::Allocation(allocation) = value.kind
                    {
                        let previous = entry_views
                            .cell_route(entry_state, cell, &value)
                            .or_else(|| entry_allocations.get(&allocation.id).copied());
                        changed = previous != Some(route);
                    }
                    (value, route)
                }));
            }
            if !changed {
                continue;
            }
            if let [cell] = cells.as_slice()
                && !emitted.insert(*cell)
            {
                continue;
            }
            let values = export.encode_cell_alternatives(
                ty,
                &target,
                path,
                output.iter().map(|(value, route)| BoundaryValue {
                    value,
                    route: *route,
                }),
            );
            if !values.is_empty() {
                let edit = if cells.len() == 1 {
                    typed::CellPost::Replace(values)
                } else {
                    typed::CellPost::WeakJoin(values)
                };
                export.post.cells.push((target, edit));
            }
        }
        Ok(())
    }
}
