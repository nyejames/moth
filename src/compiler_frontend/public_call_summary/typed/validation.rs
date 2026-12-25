//! Typed call shape, symbolic ownership and declaration-layout validation.

use super::super::{
    CallEndpoint, CallField, PublicCallParameterAccess, allocation_error, strictly_sorted,
};
use super::guard::{GuardFacts, IdentityKind, Literal, Predicate, ProjectionCongruence, Role};
use super::lane::{
    Component, DecisionCursor, Lane, OrderedDescriptor, OrderedFreshRecipe, OrderedStream, Product,
    ReturningFactor, align_factors,
};
use super::{
    BindingPost, CellPort, CellPost, Coverage, Derivation, EntryPort, ExportPort, FamilyPort,
    FamilyPost, ObjectRef, OpaqueClause, OpaqueDestination, OpaqueSource, OpaqueSources,
    OutputPort, PathAccess, PermissionRequirement, PermissionTarget, PortId, Post, ReachBound,
    ReachKind, ReceiverDependency, RetainedRoute, ScalarSource, ScalarSourceBound, StorageKind,
    SupportId, TypedCallAllocationFacts, ValueRef, ValueSource,
};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub(crate) struct Shape<'a> {
    pub parameters: &'a [PublicCallParameterAccess],
    pub ports: &'a [EntryPort],
    pub support_count: usize,
    pub success_slots: Option<usize>,
    pub error_slot: bool,
}

/// Only the direct public projection may report an absent provider declaration.
/// A wrong kind, missing field, or unresolved strict layout is always invalid.
pub(crate) enum OrderedLookup<T> {
    Found(T),
    MissingProvider,
    Invalid,
}

/// Layout lookup stays with the signature owner. In particular a private
/// nominal's stable identity is not a substitute for its declaration layout.
pub(crate) trait Layout {
    type Type: Ord + Clone;

    fn parameter(&self, index: usize) -> Option<CallEndpoint<Self::Type>>;
    fn result(&self, error: bool, slot: usize) -> Option<CallEndpoint<Self::Type>>;
    fn child(&self, ty: &Self::Type, selector: CallField) -> Option<CallEndpoint<Self::Type>>;
    fn stable(&self, ty: &CanonicalTypeIdentity) -> Option<CallEndpoint<Self::Type>>;
    fn matches_identity(&self, endpoint: &Self::Type, identity: &CanonicalTypeIdentity) -> bool {
        self.stable(identity)
            .is_some_and(|known| &known.ty == endpoint)
    }
    fn children(&self, ty: &Self::Type, visit: &mut dyn FnMut(CallEndpoint<Self::Type>));

    fn ordered_child(
        &self,
        ty: &Self::Type,
        selector: CallField,
    ) -> OrderedLookup<CallEndpoint<Self::Type>> {
        match self.child(ty, selector) {
            Some(child) => OrderedLookup::Found(child),
            None => OrderedLookup::Invalid,
        }
    }

    /// This is a query on the actual reached type, not a reverse identity lookup.
    /// Layouts that do not support ordered recipes must fail closed.
    fn ordered_struct_field_count(&self, _ty: &Self::Type) -> OrderedLookup<usize> {
        OrderedLookup::Invalid
    }
}

struct LayoutCheck<'a, L: Layout> {
    layout: &'a L,
    entries: Vec<Option<CallEndpoint<L::Type>>>,
    ports: &'a [EntryPort],
    error: bool,
}

impl OrderedDescriptor {
    /// Pending may install authority, but no row is available to check its shape.
    pub(in crate::compiler_frontend::public_call_summary) fn validate_pending(
        &self,
        parameters: &[PublicCallParameterAccess],
        declared_outcomes: Option<(Option<usize>, bool)>,
    ) -> Result<(), InfrastructureFailure> {
        let shape = Shape {
            parameters,
            ports: &self.ports,
            support_count: self.support_count,
            success_slots: declared_outcomes.and_then(|(slots, _)| slots),
            error_slot: declared_outcomes.is_some_and(|(_, error)| error),
        };
        if declared_outcomes.is_some() {
            shape.validate_ordered_outcome(self)?;
        }
        shape.validate_ports()?;
        shape.validate_ordered_streams(self, None)
    }

    /// Whether any stream carries qualified construction recipes. A scalar-only
    /// descriptor stays on its existing allocation-free fast path.
    pub(crate) fn has_fresh(&self) -> bool {
        self.streams.iter().any(OrderedStream::is_qualified)
    }

    /// Prove every authored destination against the declaration, even without
    /// a Known row. Shape and custody are checked separately by admission.
    pub(crate) fn validate_ordered_layout(
        &self,
        layout: &impl Layout,
    ) -> Result<(), InfrastructureFailure> {
        // Only qualified descriptors need recipe or overlap scratch. Keep the
        // resolved destinations to avoid walking them again as captured ports.
        let mut ordered_routes = self.has_fresh().then(BTreeMap::new);
        let mut destinations = FxHashMap::default();
        if let Some(routes) = ordered_routes.as_mut() {
            for stream in &*self.streams {
                let support = stream.support();
                let qualified = stream.is_qualified();
                for requirement in stream.permissions() {
                    let PermissionTarget::Cell(port) = requirement.target else {
                        return Err(allocation_error("invalid ordered store permission"));
                    };
                    let destination = self.ordered_destination(layout, port, support, routes)?;
                    if !qualified {
                        validate_ordered_scalar(destination.as_ref())?;
                    }
                    destinations.insert(port, destination);
                }
                if qualified {
                    for (port, recipe) in stream.operations() {
                        let destination = destinations
                            .get(&port)
                            .ok_or_else(|| {
                                allocation_error("ordered store lacks a cell permission")
                            })?
                            .as_ref();
                        if let Some(recipe) = recipe {
                            if let Some(destination) = destination {
                                validate_ordered_recipe(layout, destination, recipe)?;
                            }
                        } else {
                            validate_ordered_scalar(destination)?;
                        }
                    }
                }
            }
            for &(support, port) in &*self.snapshot_cells {
                let destination = self.ordered_destination(layout, port, support, routes)?;
                validate_ordered_scalar(destination.as_ref())?;
                destinations.insert(port, destination);
            }
        }
        for (index, entry) in self.ports.iter().enumerate() {
            let port = PortId(index as u32);
            if destinations.contains_key(&port) {
                continue;
            }
            let endpoint = self.ordered_capture(layout, entry, None)?;
            // Shape already proved that the certified routes are named cells.
            // Look up scalar authority only when the edge's allocation type
            // could contradict its label.
            if ordered_routes.is_none()
                && matches!(entry, EntryPort::Edge(..))
                && endpoint.is_some_and(|endpoint| endpoint.allocation)
                && self.certifies_cell(port)
            {
                return Err(incompatible_ordered_scalar());
            }
        }
        for slot in 0..self.result_supports.len() {
            if !layout
                .result(false, slot)
                .is_some_and(|result| !result.allocation)
            {
                return Err(allocation_error(
                    "incompatible ordered scalar result layout",
                ));
            }
        }
        Ok(())
    }

    fn certifies_cell(&self, port: PortId) -> bool {
        let target = PermissionTarget::Cell(port);
        self.streams.iter().any(|stream| {
            stream
                .permissions()
                .binary_search_by(|entry| entry.target.cmp(&target))
                .is_ok()
        }) || self.snapshot_cells.iter().any(|&(_, cell)| cell == port)
    }

    fn ordered_capture<L: Layout>(
        &self,
        layout: &L,
        entry: &EntryPort,
        mut ordered: Option<(SupportId, &mut OrderedRoutes<L::Type>)>,
    ) -> Result<Option<CallEndpoint<L::Type>>, InfrastructureFailure> {
        let certified = ordered.is_some();
        let invalid = || {
            allocation_error(if certified {
                "invalid ordered store declaration route"
            } else {
                "typed entry port has no declaration endpoint"
            })
        };
        let (parameter, path, edge) = match entry {
            EntryPort::Wrapper(parameter)
            | EntryPort::Immediate(parameter)
            | EntryPort::Terminal(parameter) => (*parameter, &[][..], None),
            EntryPort::Value { parameter, path } => (*parameter, path.as_ref(), None),
            EntryPort::Edge(holder, selector) => {
                let Some(EntryPort::Value { parameter, path }) = self.ports.get(holder.0 as usize)
                else {
                    return Err(invalid());
                };
                (*parameter, path.as_ref(), Some(*selector))
            }
        };
        let mut endpoint = layout.parameter(parameter).ok_or_else(invalid)?;
        let prefixes = path.iter().map(|&selector| (selector, false));
        for (selector, final_edge) in prefixes.chain(edge.map(|selector| (selector, true))) {
            if ((final_edge || certified) && !endpoint.allocation)
                || (certified && !matches!(selector, CallField::Field(_)))
            {
                return Err(invalid());
            }
            let child = match layout.ordered_child(&endpoint.ty, selector) {
                OrderedLookup::Found(child) => child,
                OrderedLookup::MissingProvider => return Ok(None),
                OrderedLookup::Invalid => return Err(invalid()),
            };
            if let Some((support, routes)) = ordered.as_mut() {
                let use_kind = if final_edge {
                    OrderedRouteUse::Store(*support)
                } else {
                    OrderedRouteUse::Prefix
                };
                let previous = *routes.entry((endpoint.ty, selector)).or_insert(use_kind);
                if previous != use_kind {
                    return Err(allocation_error(match (previous, use_kind) {
                        (OrderedRouteUse::Store(_), OrderedRouteUse::Store(_)) => {
                            "potentially equal ordered destinations cross support ownership"
                        }
                        _ => "ordered store retargets a holder prefix",
                    }));
                }
            }
            endpoint = child;
        }
        Ok(Some(endpoint))
    }

    fn ordered_destination<L: Layout>(
        &self,
        layout: &L,
        port: PortId,
        support: SupportId,
        routes: &mut OrderedRoutes<L::Type>,
    ) -> Result<Option<CallEndpoint<L::Type>>, InfrastructureFailure> {
        let Some(entry @ EntryPort::Edge(..)) = self.ports.get(port.0 as usize) else {
            return Err(allocation_error("invalid ordered store declaration route"));
        };
        self.ordered_capture(layout, entry, Some((support, routes)))
    }
}

type OrderedRoutes<T> = BTreeMap<(T, CallField), OrderedRouteUse>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum OrderedRouteUse {
    Prefix,
    Store(SupportId),
}

fn validate_ordered_scalar<T>(
    destination: Option<&CallEndpoint<T>>,
) -> Result<(), InfrastructureFailure> {
    if destination.is_some_and(|destination| destination.allocation) {
        return Err(incompatible_ordered_scalar());
    }
    Ok(())
}

fn incompatible_ordered_scalar() -> InfrastructureFailure {
    allocation_error("incompatible ordered scalar store layout")
}

/// A recipe names the complete scalar fields of the actual allocation reached
/// from the formal. A different handle with the same canonical identity cannot
/// supply the declaration or its fields.
fn validate_ordered_recipe<L: Layout>(
    layout: &L,
    destination: &CallEndpoint<L::Type>,
    recipe: &OrderedFreshRecipe,
) -> Result<(), InfrastructureFailure> {
    if !destination.allocation || !layout.matches_identity(&destination.ty, &recipe.allocation) {
        return Err(allocation_error(
            "incompatible ordered fresh allocation layout",
        ));
    }
    let count = match layout.ordered_struct_field_count(&destination.ty) {
        OrderedLookup::Found(count) => count,
        OrderedLookup::MissingProvider => return Ok(()),
        OrderedLookup::Invalid => {
            return Err(allocation_error(
                "ordered fresh destination has no declared struct layout",
            ));
        }
    };
    match recipe.fields.len().cmp(&count) {
        std::cmp::Ordering::Less => {
            return Err(allocation_error(
                "ordered fresh allocation omits a declared field",
            ));
        }
        std::cmp::Ordering::Greater => {
            return Err(allocation_error(
                "ordered fresh allocation is missing a declared field",
            ));
        }
        std::cmp::Ordering::Equal => {}
    }
    for (ordinal, field) in recipe.fields.iter().enumerate() {
        let ordinal = u32::try_from(ordinal).map_err(|error| {
            allocation_error(format!("ordered fresh field ordinal overflow: {error}"))
        })?;
        match layout.ordered_child(&destination.ty, CallField::Field(ordinal)) {
            OrderedLookup::Found(child)
                if !child.allocation && layout.matches_identity(&child.ty, field) => {}
            // The containing declaration and its ordinal count are already known.
            _ => {
                return Err(allocation_error(
                    "incompatible ordered fresh scalar field layout",
                ));
            }
        }
    }
    #[cfg(feature = "benchmark_counters")]
    increment_frontend_counter(FrontendCounter::BorrowOrderedFreshLayoutChecks);
    Ok(())
}

impl TypedCallAllocationFacts {
    #[cfg(test)]
    pub(crate) fn validate(&self, shape: &Shape<'_>) -> Result<(), InfrastructureFailure> {
        self.validate_with_ordered(shape, None)
    }

    pub(crate) fn validate_with_ordered(
        &self,
        shape: &Shape<'_>,
        expected: Option<&Arc<OrderedDescriptor>>,
    ) -> Result<(), InfrastructureFailure> {
        if let Some(expected) = expected {
            return self.validate_certified_scalar(shape, expected);
        }
        if !strictly_sorted(&self.may_retain)
            || self
                .may_retain
                .iter()
                .any(|&param| param >= shape.parameters.len())
        {
            return Err(allocation_error("invalid executed retention set"));
        }
        shape.validate_ports()?;
        if !strictly_sorted(&self.permissions)
            || self.permissions.iter().any(|item| !shape.permission(item))
        {
            return Err(allocation_error("invalid executed permission set"));
        }
        let congruence = ProjectionCongruence::new(shape.ports);
        self.visit_permission_prefixes(|factor| {
            shape.validate_flat_lane(
                factor,
                &congruence,
                None,
                &mut Vec::new(),
                &mut |product, _| {
                    if product.components().is_empty() {
                        Ok(())
                    } else {
                        Err(allocation_error("typed permission prefix contains posts"))
                    }
                },
            )
        })?;
        shape.validate_lane(&self.success, shape.success_slots, &congruence)?;
        shape.validate_lane(&self.error, shape.error_slot.then_some(1), &congruence)
    }

    /// Allow-list for the infallible ordered certificate, shared by scalar-only and
    /// qualified fresh streams.
    ///
    /// | Field | Certified encoding |
    /// |---|---|
    /// | `ports`, `support_count` | Exact frozen coordinate table and support vocabulary. |
    /// | `may_retain` | Empty. Neither the stores nor the proved helper prefix retain a formal. |
    /// | `permissions` | Exactly the distinct certified destinations as `Cell`; empty guards and no prefixes. No `Referent`, `Reach`, or extra `Cell`. |
    /// | `success` | Qualified factors, then scalar factors, each in descriptor index order; then at most one unconditional snapshot product. No decisions, reach prefixes, or additional arms. |
    /// | `error` | `Bottom`. The ABI has exactly the certified success slots and no error slot. |
    /// | Ordered factor | Exact descriptor revision and stream index. The stream's support, authored operations and permissions belong to that descriptor. |
    /// | Ordered operation | One scalar store port or one fresh store port and its nominal allocation recipe. |
    /// | Ordered fresh recipe | Exact allocation identity, then each declared field's canonical identity in ordinal order with no missing or extra field. The destination layout must resolve to the same allocation identity. |
    /// | Snapshot product | Exactly the certified remaining supports, one post each. No alternatives or empty extra supports. |
    /// | Post `cells` | Exactly the certified named scalar destinations on that support: one replacement value each. No weak joins, absence, prefix/terminal/slot edits. |
    /// | Post `results` | Exactly the certified slots on that support. |
    /// | Cell and result payloads | `Scalar(Independent)`, no dependencies (including loans or graph preimages), no permission restriction or derived access. |
    /// | Post `bindings`, `families`, `retained`, `coverage` | Empty collections and `Complete` coverage; no retained objects, witnesses, opaque sources or reach. |
    fn validate_certified_scalar(
        &self,
        shape: &Shape<'_>,
        expected: &Arc<OrderedDescriptor>,
    ) -> Result<(), InfrastructureFailure> {
        let Self {
            ports: _,
            support_count: _,
            success,
            error: _,
            may_retain,
            permissions,
        } = self;
        self.validate_ordered_binding(expected)?;
        if !may_retain.is_empty() {
            return Err(allocation_error(
                "ordered scalar call cannot retain an entry formal",
            ));
        }
        shape.validate_ports()?;
        shape.validate_ordered_outcome(expected)?;
        shape.validate_ordered_streams(expected, Some(permissions))?;
        #[cfg(feature = "benchmark_counters")]
        increment_frontend_counter(FrontendCounter::BorrowOrderedValidationBranches);
        let remaining = &success.factors()[expected.streams.len()..];
        match remaining {
            [] if expected.snapshot_cells.is_empty() && expected.result_supports.is_empty() => {
                Ok(())
            }
            [Lane::Returning(product)] if !product.components().is_empty() => {
                shape.validate_ordered_snapshot(expected, product)
            }
            _ => Err(allocation_error(
                "ordered scalar call adds an uncertified outcome arm or suppresses certified success",
            )),
        }
    }

    /// Custody is independent of canonical row equality. Also run this on
    /// retained rows before the transition equality fast path.
    pub(crate) fn validate_ordered_binding(
        &self,
        expected: &Arc<OrderedDescriptor>,
    ) -> Result<(), InfrastructureFailure> {
        if self.ports.as_slice() != expected.ports.as_ref() {
            return Err(allocation_error(
                "ordered typed call changed its entry routes",
            ));
        }
        if self.support_count != expected.support_count {
            return Err(allocation_error(
                "ordered typed call changed its support vocabulary",
            ));
        }
        if !matches!(self.error, Lane::Bottom) {
            return Err(allocation_error(
                "ordered typed call has an undeclared error outcome",
            ));
        }
        let mut previous = None;
        for lane in self.success.factors().iter().take(expected.streams.len()) {
            let Lane::Ordered(factor) = lane else {
                return Err(allocation_error(
                    "ordered typed call is missing its required stream",
                ));
            };
            if !Arc::ptr_eq(&factor.descriptor, expected) {
                return Err(allocation_error(
                    "foreign or stale ordered typed call authority",
                ));
            }
            let Some(key) = factor.packing_key() else {
                return Err(allocation_error("invalid ordered typed call stream"));
            };
            if previous.is_some_and(|previous| previous >= key) {
                return Err(allocation_error(
                    "misordered or duplicate ordered typed call stream",
                ));
            }
            previous = Some(key);
        }
        if expected.streams.is_empty() || self.success.factors().len() < expected.streams.len() {
            return Err(allocation_error(
                "ordered typed call is missing its required stream",
            ));
        }
        Ok(())
    }
}

impl TypedCallAllocationFacts {
    #[cfg(test)]
    pub(crate) fn validate_layout(
        &self,
        shape: &Shape<'_>,
        layout: &impl Layout,
    ) -> Result<(), InfrastructureFailure> {
        self.validate(shape)?;
        self.validate_layout_in_ports(shape.ports, layout)
    }

    pub(crate) fn validate_layout_after_shape(
        &self,
        layout: &impl Layout,
    ) -> Result<(), InfrastructureFailure> {
        self.validate_layout_in_ports(&self.ports, layout)
    }

    fn validate_layout_in_ports(
        &self,
        ports: &[EntryPort],
        layout: &impl Layout,
    ) -> Result<(), InfrastructureFailure> {
        if let Some(Lane::Ordered(factor)) = self.success.factors().first() {
            // Shape has already matched every stream, cell and result to the
            // exact expected certificate. Do not walk the same row again.
            return factor.descriptor.validate_ordered_layout(layout);
        }
        let mut check = LayoutCheck {
            layout,
            entries: vec![None; ports.len()],
            ports,
            error: false,
        };
        // Keep declaration failure order: an unavailable provider path can defer validation.
        for index in 0..ports.len() {
            check
                .resolve_entry(index)
                .ok_or_else(|| allocation_error("typed entry port has no declaration endpoint"))?;
        }
        for requirement in &self.permissions {
            let valid = match &requirement.target {
                PermissionTarget::Cell(_) => true,
                PermissionTarget::Referent(port) => check.entry(*port).allocation,
                PermissionTarget::Reach(bound) => check.bound(bound, |endpoint| {
                    bound.region != ReachKind::Referent || endpoint.allocation
                }),
            };
            if !valid {
                return Err(allocation_error(
                    "incompatible typed call permission layout",
                ));
            }
        }
        self.visit_permission_prefixes(|factor| check.lane(factor))?;
        check.lane(&self.success)?;
        check.error = true;
        check.lane(&self.error)
    }
}

impl<L: Layout> LayoutCheck<'_, L> {
    fn path(
        &self,
        mut endpoint: CallEndpoint<L::Type>,
        path: &[CallField],
    ) -> Option<CallEndpoint<L::Type>> {
        for &selector in path {
            endpoint = self.layout.child(&endpoint.ty, selector)?;
        }
        Some(endpoint)
    }

    fn resolve_entry(&mut self, index: usize) -> Option<&CallEndpoint<L::Type>> {
        if self.entries[index].is_none() {
            let layout = self.layout;
            let endpoint = match self.ports[index] {
                EntryPort::Wrapper(parameter)
                | EntryPort::Immediate(parameter)
                | EntryPort::Terminal(parameter) => layout.parameter(parameter)?,
                EntryPort::Value {
                    parameter,
                    ref path,
                } => self.path(layout.parameter(parameter)?, path)?,
                EntryPort::Edge(holder, selector) => {
                    // The shape check requires a Value holder, which may follow this edge.
                    let root = self.resolve_entry(holder.0 as usize)?;
                    root.allocation.then_some(())?;
                    layout.child(&root.ty, selector)?
                }
            };
            self.entries[index] = Some(endpoint);
        }
        self.entries[index].as_ref()
    }

    fn entry(&self, port: PortId) -> &CallEndpoint<L::Type> {
        self.entries[port.0 as usize]
            .as_ref()
            .expect("resolved entry endpoint")
    }

    fn export_endpoint(&self, export: &ExportPort) -> Option<CallEndpoint<L::Type>> {
        let (root, path) = match export {
            ExportPort::Result(path) => (
                self.layout.result(self.error, path.slot),
                path.path.as_slice(),
            ),
            ExportPort::Binding(parameter) | ExportPort::PrivateTerminal(parameter) => {
                (self.layout.parameter(*parameter), &[][..])
            }
            ExportPort::Cell(path) | ExportPort::RetainedSlot(path) => {
                (self.layout.parameter(path.index), path.path.as_slice())
            }
        };
        self.path(root?, path)
    }

    fn object(&self, object: &ObjectRef, post: &Post) -> Option<Cow<'_, CallEndpoint<L::Type>>> {
        match object {
            ObjectRef::Entry(port) => Some(Cow::Borrowed(self.entry(*port))),
            ObjectRef::Exact(export) => self.export_endpoint(export).map(Cow::Owned),
            ObjectRef::Family(_, identity) | ObjectRef::RoutedFamily(_, identity) => {
                post.retained
                    .binary_search_by(|(key, _)| key.cmp(object))
                    .ok()?;
                self.layout.stable(identity).map(Cow::Owned)
            }
        }
    }

    fn cell(&self, cell: &CellPort, post: &Post) -> Option<Cow<'_, CallEndpoint<L::Type>>> {
        match cell {
            CellPort::Slot(wrapper) => self.object(wrapper, post),
            CellPort::Terminal(port) => Some(Cow::Borrowed(self.entry(*port))),
            CellPort::Edge(holder, selector) => self.field(holder, *selector, post).map(Cow::Owned),
        }
    }

    fn field(
        &self,
        holder: &ObjectRef,
        selector: CallField,
        post: &Post,
    ) -> Option<CallEndpoint<L::Type>> {
        let holder = self.object(holder, post)?;
        holder.allocation.then_some(())?;
        self.layout.child(&holder.ty, selector)
    }

    fn bound(
        &self,
        bound: &ReachBound,
        mut endpoint: impl FnMut(&CallEndpoint<L::Type>) -> bool,
    ) -> bool {
        let mut remaining = BTreeSet::new();
        for ty in &bound.types {
            let Some(resolved) = self.layout.stable(ty).filter(&mut endpoint) else {
                return false;
            };
            remaining.insert(resolved.ty);
        }
        let pending = bound
            .roots
            .iter()
            .filter_map(|port| {
                let root = self.entry(*port);
                (bound.region != ReachKind::Referent || root.allocation).then(|| root.ty.clone())
            })
            .collect();
        self.reaches_types(pending, remaining, bound.region != ReachKind::Cell)
    }

    fn reaches_types(
        &self,
        mut pending: Vec<L::Type>,
        mut remaining: BTreeSet<L::Type>,
        descend: bool,
    ) -> bool {
        let mut visited = BTreeSet::new();
        while let Some(ty) = pending.pop() {
            remaining.remove(&ty);
            if remaining.is_empty() {
                return true;
            }
            if descend && visited.insert(ty.clone()) {
                self.layout
                    .children(&ty, &mut |child| pending.push(child.ty));
            }
        }
        false
    }

    fn opaque_bound(
        &self,
        bound: &ReachBound,
        endpoint: impl FnMut(&CallEndpoint<L::Type>) -> bool,
    ) -> bool {
        (bound.region != ReachKind::Referent
            || bound.roots.iter().all(|port| self.entry(*port).allocation))
            && self.bound(bound, endpoint)
    }

    fn opaque_values(&self, sources: &[OpaqueSource], target: &CallEndpoint<L::Type>) -> bool {
        let mut reachable = None;
        let mut relevant = |source: &CallEndpoint<L::Type>| {
            source.ty == target.ty
                || reachable
                    .get_or_insert_with(|| {
                        let mut visited = BTreeSet::new();
                        let mut pending = Vec::new();
                        self.layout
                            .children(&target.ty, &mut |child| pending.push(child.ty));
                        while let Some(ty) = pending.pop() {
                            if !visited.contains(&ty) {
                                self.layout
                                    .children(&ty, &mut |child| pending.push(child.ty));
                                visited.insert(ty);
                            }
                        }
                        visited
                    })
                    .contains(&source.ty)
        };
        sources.iter().all(|source| match source {
            OpaqueSource::Value(port) => relevant(self.entry(*port)),
            OpaqueSource::Reach(bound) => self.opaque_bound(bound, &mut relevant),
        })
    }

    fn opaque_clause(&self, clause: &OpaqueClause, post: &Post) -> bool {
        let sources = &clause.sources;
        if !self.dependencies(&sources.loans, post)
            || !sources.dependencies.iter().all(|source| match source {
                OpaqueSource::Value(_) => true,
                OpaqueSource::Reach(bound) => self.opaque_bound(bound, |_| true),
            })
        {
            return false;
        }
        match &clause.destination {
            OpaqueDestination::Location(location) => {
                let target = match location {
                    OutputPort::Binding(wrapper) => self.object(wrapper, post),
                    OutputPort::Cell(cell) => self.cell(cell, post),
                    OutputPort::Family(family) => self
                        .field(&family.receiver, family.selector, post)
                        .map(Cow::Owned),
                    OutputPort::Result(slot) => {
                        self.layout.result(self.error, *slot).map(Cow::Owned)
                    }
                };
                target.is_some_and(|target| {
                    (sources.links.is_empty()
                        || matches!(location, OutputPort::Binding(_))
                            && sources
                                .links
                                .iter()
                                .all(|port| self.entry(*port).ty == target.ty))
                        && self.opaque_values(&sources.values, &target)
                })
            }
            OpaqueDestination::WritableReach(bound) => {
                self.opaque_bound(bound, |target| self.opaque_values(&sources.values, target))
                    && sources
                        .links
                        .iter()
                        .all(|source| self.opaque_reach_can_link(bound, &self.entry(*source).ty))
            }
        }
    }

    fn opaque_reach_can_link(&self, bound: &ReachBound, ty: &L::Type) -> bool {
        bound.region == ReachKind::EntryStructure
            && bound
                .types
                .iter()
                .any(|identity| self.layout.matches_identity(ty, identity))
            && bound.roots.iter().any(|root| {
                let binding = match &self.ports[root.0 as usize] {
                    EntryPort::Wrapper(_) | EntryPort::Immediate(_) => true,
                    EntryPort::Value { path, .. } => path.is_empty(),
                    EntryPort::Terminal(_) | EntryPort::Edge(..) => false,
                };
                binding && &self.entry(*root).ty == ty
            })
    }

    fn dependencies(&self, dependencies: &[ReceiverDependency], post: &Post) -> bool {
        dependencies.iter().all(|dependency| match dependency {
            ReceiverDependency::Known(receivers) | ReceiverDependency::Graph(receivers) => {
                receivers.iter().all(|receiver| {
                    self.object(receiver, post)
                        .is_some_and(|endpoint| endpoint.allocation)
                })
            }
            ReceiverDependency::Unresolved(bound) => self.bound(bound, |ty| ty.allocation),
            ReceiverDependency::Selection(port) | ReceiverDependency::Carried(port) => {
                matches!(
                    self.ports.get(port.0 as usize),
                    Some(EntryPort::Value { .. })
                ) && self
                    .entries
                    .get(port.0 as usize)
                    .and_then(Option::as_ref)
                    // An allocation lends itself, so only a callback can carry loans alone.
                    .is_some_and(|endpoint| {
                        !matches!(dependency, ReceiverDependency::Carried(_))
                            || !endpoint.allocation
                    })
            }
            ReceiverDependency::SelectionRetained(object, selector) => {
                self.field(object, *selector, post).is_some()
            }
            ReceiverDependency::SelectionUnknown => true,
        })
    }

    fn value(&self, value: &ValueRef, target: &CallEndpoint<L::Type>, post: &Post) -> bool {
        let source = match &value.source {
            ValueSource::Allocation(reference) => {
                target.allocation
                    && self
                        .object(reference, post)
                        .is_some_and(|source| source.ty == target.ty)
            }
            ValueSource::Scalar(source) => {
                !target.allocation
                    && match source {
                        ScalarSource::Independent => true,
                        ScalarSource::EntryValue(port) => self.entry(*port).ty == target.ty,
                        ScalarSource::Unresolved(ScalarSourceBound::Values(ports)) => {
                            ports.iter().all(|port| self.entry(*port).ty == target.ty)
                        }
                        ScalarSource::Unresolved(ScalarSourceBound::Reach(bound)) => {
                            self.bound(bound, |source| source.ty == target.ty)
                        }
                    }
            }
        };
        source && self.dependencies(&value.dependencies, post)
    }

    fn validate_retained(&self, post: &Post) -> Result<(), InfrastructureFailure> {
        for (object, witness) in &post.retained {
            let valid = match object {
                ObjectRef::Exact(export) => self.export_endpoint(export).is_some_and(|endpoint| {
                    (object.retained_kind() == Some(StorageKind::Wrapper) || endpoint.allocation)
                        && witness.as_ref().is_some_and(|stable| {
                            self.layout.matches_identity(&endpoint.ty, stable)
                        })
                }),
                ObjectRef::Family(kind, identity) => self
                    .layout
                    .stable(identity)
                    .is_some_and(|endpoint| *kind == StorageKind::Wrapper || endpoint.allocation),
                ObjectRef::RoutedFamily(anchor, identity) => {
                    let endpoint = self.export_endpoint(anchor);
                    let family = self.layout.stable(identity).filter(|ty| ty.allocation);
                    endpoint.zip(family).is_some_and(|(endpoint, family)| {
                        // Only an elided suffix can change the type below the anchor.
                        let descend = match anchor {
                            ExportPort::Result(path) => {
                                path.path.last().is_some_and(|key| key.is_collapsed())
                            }
                            ExportPort::Cell(path) | ExportPort::RetainedSlot(path) => {
                                path.path.last().is_some_and(|key| key.is_collapsed())
                            }
                            ExportPort::Binding(_) | ExportPort::PrivateTerminal(_) => false,
                        };
                        endpoint.allocation
                            && (endpoint.ty == family.ty
                                || descend
                                    && self.reaches_types(
                                        vec![endpoint.ty],
                                        BTreeSet::from([family.ty]),
                                        true,
                                    ))
                    })
                }
                ObjectRef::Entry(_) => false,
            };
            if !valid {
                let stable = match object {
                    ObjectRef::Family(_, stable) | ObjectRef::RoutedFamily(_, stable) => stable,
                    _ => witness.as_ref().expect("validated retained type witness"),
                };
                let lane = if self.error { "error" } else { "success" };
                return Err(allocation_error(format!(
                    "incompatible typed call layout: retained {object:?} as {stable:?} in {lane} lane"
                )));
            }
        }
        Ok(())
    }

    fn post(&self, post: &Post) -> Result<(), InfrastructureFailure> {
        let require = |condition, category| {
            if condition {
                Ok(())
            } else {
                let lane = if self.error { "error" } else { "success" };
                Err(allocation_error(format!(
                    "incompatible typed call layout: {category} in {lane} lane"
                )))
            }
        };
        self.validate_retained(post)?;
        require(
            post.bindings.iter().all(|(wrapper, edit)| {
                let Some(target) = self.object(wrapper, post) else {
                    return false;
                };
                let (source, route) = match edit {
                    BindingPost::OwnSlot => return true,
                    BindingPost::Link(wrapper, route) => (self.object(wrapper, post), route),
                    BindingPost::Projected(cell, route) => (self.cell(cell, post), route),
                };
                source.is_some_and(|source| source.ty == target.ty)
                    && self.dependencies(&route.dependencies, post)
            }),
            "binding",
        )?;
        for (target, edit) in &post.cells {
            let lane = if self.error { "error" } else { "success" };
            let endpoint = self.cell(target, post).ok_or_else(|| {
                allocation_error(format!(
                    "incompatible typed call layout: cell {target:?} in {lane} lane"
                ))
            })?;
            let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = edit;
            for value in values.iter().flatten() {
                if !self.value(value, &endpoint, post) {
                    return Err(allocation_error(format!(
                        "incompatible typed call layout: cell {target:?} has payload {value:?} in {lane} lane"
                    )));
                }
            }
        }
        require(
            post.families.iter().all(|(family, edit)| {
                self.field(&family.receiver, family.selector, post)
                    .is_some_and(|target| {
                        let (FamilyPost::Extend(members) | FamilyPost::ReplaceAll(members)) = edit;
                        members
                            .iter()
                            .all(|(member, _)| self.value(member, &target, post))
                    })
            }),
            "family member",
        )?;
        require(
            post.results.iter().all(|(slot, value)| {
                self.layout
                    .result(self.error, *slot)
                    .is_some_and(|target| self.value(value, &target, post))
            }),
            "result payload",
        )?;
        require(
            post.coverage
                .clauses()
                .iter()
                .all(|clause| self.opaque_clause(clause, post)),
            "opaque destination or source certificate",
        )
    }

    fn lane(&self, lane: &Lane) -> Result<(), InfrastructureFailure> {
        lane.visit_nodes(
            &mut (),
            |_, predicate| {
                if let Predicate::Equal(kind, left, right) = predicate {
                    let left = self.entry(left);
                    let right = self.entry(right);
                    if left.ty != right.ty || kind == IdentityKind::Allocation && !left.allocation {
                        return Err(allocation_error("incompatible endpoints in typed guard"));
                    }
                }
                Ok(true)
            },
            |_, _, front| match front {
                ReturningFactor::Snapshot(product) => product
                    .components()
                    .iter()
                    .flat_map(|component| &component.alternatives)
                    .try_for_each(|post| self.post(post)),
                ReturningFactor::Ordered(_) => Err(allocation_error(
                    "ordered factor is outside its certified layout",
                )),
            },
        )
    }
}

impl Shape<'_> {
    fn port(&self, id: PortId) -> Option<&EntryPort> {
        self.ports.get(id.0 as usize)
    }

    fn validate_ports(&self) -> Result<(), InfrastructureFailure> {
        let mut seen = BTreeSet::new();
        for port in self.ports {
            let valid = match port {
                EntryPort::Wrapper(param)
                | EntryPort::Immediate(param)
                | EntryPort::Terminal(param)
                | EntryPort::Value {
                    parameter: param, ..
                } => *param < self.parameters.len(),
                EntryPort::Edge(holder, _) => {
                    matches!(self.port(*holder), Some(EntryPort::Value { .. }))
                }
            };
            if !valid || !seen.insert(port) {
                return Err(allocation_error("invalid or duplicate typed entry port"));
            }
        }
        Ok(())
    }

    fn primary_identity(&self, port: PortId) -> Option<IdentityKind> {
        Some(match self.port(port)? {
            EntryPort::Wrapper(_) | EntryPort::Immediate(_) => IdentityKind::Wrapper,
            EntryPort::Terminal(_) | EntryPort::Edge(..) => IdentityKind::Cell,
            EntryPort::Value { .. } => IdentityKind::Allocation,
        })
    }

    fn identity(&self, port: PortId, kind: IdentityKind) -> bool {
        self.primary_identity(port) == Some(kind)
            || kind == IdentityKind::Cell
                && matches!(self.port(port), Some(EntryPort::Immediate(_)))
    }

    fn guard_predicate(&self, predicate: Predicate) -> bool {
        match predicate {
            Predicate::Role(port, _) => matches!(self.port(port), Some(EntryPort::Wrapper(_))),
            Predicate::Equal(kind, left, right) => {
                left < right && self.identity(left, kind) && self.identity(right, kind)
            }
            Predicate::Writable(port) => self.port(port).is_some(),
            Predicate::DerivedFrom(left, right) => {
                self.port(left).is_some() && self.port(right).is_some()
            }
        }
    }

    fn permission(&self, requirement: &PermissionRequirement) -> bool {
        let cell = |port| {
            matches!(
                self.port(port),
                Some(EntryPort::Terminal(_) | EntryPort::Edge(..))
            )
        };
        let target = &requirement.target;
        let valid = match target {
            PermissionTarget::Cell(port) => cell(*port),
            PermissionTarget::Referent(port) => self.entry_value(*port),
            PermissionTarget::Reach(bound) => {
                !bound.roots.is_empty()
                    && !bound.types.is_empty()
                    && strictly_sorted(&bound.roots)
                    && strictly_sorted(&bound.types)
                    && bound.roots.iter().all(|&port| match bound.region {
                        ReachKind::Cell => cell(port),
                        ReachKind::Referent => self.entry_value(port),
                        ReachKind::EntryStructure => cell(port) || self.entry_value(port),
                    })
            }
        };
        valid
            && target.roots().iter().all(|port| {
                self.parameters[port.parameter(self.ports)] == PublicCallParameterAccess::Mutable
            })
            && requirement
                .guard
                .0
                .iter()
                .all(|&(predicate, _)| self.guard_predicate(predicate))
    }

    fn validate_ordered_outcome(
        &self,
        descriptor: &OrderedDescriptor,
    ) -> Result<(), InfrastructureFailure> {
        if self.success_slots != Some(descriptor.result_supports.len()) || self.error_slot {
            return Err(allocation_error(
                "ordered scalar call requires an ordinary infallible outcome",
            ));
        }
        Ok(())
    }

    fn validate_ordered_streams(
        &self,
        descriptor: &OrderedDescriptor,
        permissions: Option<&[PermissionRequirement]>,
    ) -> Result<(), InfrastructureFailure> {
        if descriptor.streams.is_empty()
            || !strictly_sorted(descriptor.streams.iter().map(OrderedStream::support))
        {
            return Err(allocation_error("invalid ordered typed support order"));
        }
        let mut required = BTreeSet::new();
        let mut ordered_paths = Vec::new();
        for stream in descriptor.streams.iter() {
            if stream.support().0 as usize >= self.support_count || stream.len() < 2 {
                return Err(allocation_error(
                    "invalid ordered typed support or step count",
                ));
            }
            let mut steps = BTreeSet::new();
            let mut validate_step = |port| {
                #[cfg(feature = "benchmark_counters")]
                increment_frontend_counter(FrontendCounter::BorrowOrderedAdmissionSteps);
                let Some(EntryPort::Edge(holder, CallField::Field(_))) = self.port(port) else {
                    return Err(allocation_error("invalid ordered store route"));
                };
                let Some(EntryPort::Value { parameter, path }) = self.port(*holder) else {
                    return Err(allocation_error("invalid ordered store holder"));
                };
                if self.parameters[*parameter] != PublicCallParameterAccess::Mutable
                    || path
                        .iter()
                        .any(|selector| !matches!(selector, CallField::Field(_)))
                {
                    return Err(allocation_error("invalid ordered store route"));
                }
                if !descriptor.snapshot_cells.is_empty() && !path.is_empty() {
                    ordered_paths.push((*parameter, path.as_ref()));
                }
                steps.insert(port);
                Ok(())
            };
            if let Some(ports) = stream.scalar_ports() {
                ports.iter().copied().try_for_each(validate_step)?;
            } else {
                stream
                    .operations()
                    .try_for_each(|(port, _)| validate_step(port))?;
            }
            if stream.permissions().len() != steps.len() {
                return Err(allocation_error("ordered stream has incomplete authority"));
            }
            for (port, requirement) in steps.into_iter().zip(stream.permissions()) {
                if requirement.target != PermissionTarget::Cell(port)
                    || !requirement.guard.0.is_empty()
                    || requirement.prefix.is_some()
                {
                    return Err(allocation_error("invalid ordered authority"));
                }
                if !required.insert(port) {
                    return Err(allocation_error("ordered store crosses support ownership"));
                }
            }
        }
        if !strictly_sorted(descriptor.snapshot_cells.iter().copied()) {
            return Err(allocation_error("invalid certified snapshot cell order"));
        }
        ordered_paths.sort_unstable();
        let snapshot_support = |support: SupportId| {
            (support.0 as usize) < self.support_count
                && descriptor
                    .streams
                    .binary_search_by_key(&support, OrderedStream::support)
                    .is_err()
        };
        if !descriptor
            .result_supports
            .iter()
            .copied()
            .all(snapshot_support)
        {
            return Err(allocation_error("invalid certified scalar result owner"));
        }
        for &(support, port) in &*descriptor.snapshot_cells {
            if !snapshot_support(support)
                || !required.insert(port)
                || self.conflicts_with_ordered_prefix(port, &ordered_paths)
            {
                return Err(allocation_error("invalid certified snapshot cell route"));
            }
        }
        if let Some(permissions) = permissions
            && (permissions.len() != required.len()
                || !permissions.iter().zip(required).all(|(row, port)| {
                    let PermissionRequirement {
                        target,
                        guard,
                        prefix,
                    } = row;
                    *target == PermissionTarget::Cell(port)
                        && guard.0.is_empty()
                        && prefix.is_none()
                }))
        {
            return Err(allocation_error(
                "ordered scalar call changed its executed permission set",
            ));
        }
        Ok(())
    }

    /// Check a receiver prefix against the first ordered path at or after it.
    /// Possible-alias separation is additionally proved by the producer.
    fn conflicts_with_ordered_prefix(
        &self,
        port: PortId,
        ordered: &[(usize, &[CallField])],
    ) -> bool {
        let Some(EntryPort::Edge(holder, field @ CallField::Field(_))) = self.port(port) else {
            return true;
        };
        let Some(EntryPort::Value { parameter, path }) = self.port(*holder) else {
            return true;
        };
        if !self.writable(*holder) || path.iter().any(|part| !matches!(part, CallField::Field(_))) {
            return true;
        }
        let first = ordered.partition_point(|&(owner, route)| {
            owner < *parameter
                || owner == *parameter && route.iter().cmp(path.iter().chain([field])).is_lt()
        });
        ordered.get(first).is_some_and(|&(owner, route)| {
            owner == *parameter
                && route
                    .strip_prefix(path.as_ref())
                    .is_some_and(|rest| rest.first() == Some(field))
        })
    }

    fn validate_ordered_snapshot(
        &self,
        descriptor: &OrderedDescriptor,
        product: &Product,
    ) -> Result<(), InfrastructureFailure> {
        let independent = |value: &ValueRef| {
            let ValueRef {
                source,
                access,
                dependencies,
            } = value;
            matches!(source, ValueSource::Scalar(ScalarSource::Independent))
                && matches!(
                    access,
                    PathAccess {
                        restriction: None,
                        derived_from: None
                    }
                )
                && dependencies.is_empty()
        };
        let wrong_route =
            || allocation_error("snapshot effect is outside certified ordered routes");
        let wrong_result = || {
            allocation_error("ordered scalar result is not independent or in its certified slot")
        };
        let components = product.components();
        if !strictly_sorted(components.iter().map(|component| component.support)) {
            return Err(wrong_route());
        }
        let mut expected_cells = descriptor.snapshot_cells.iter();
        let mut result_count = 0;
        for Component {
            support,
            alternatives,
        } in components
        {
            let [
                Post {
                    bindings,
                    cells,
                    families,
                    results,
                    retained,
                    coverage,
                },
            ] = alternatives.as_slice()
            else {
                return Err(wrong_route());
            };
            if !bindings.is_empty()
                || !families.is_empty()
                || !retained.is_empty()
                || !matches!(coverage, Coverage::Complete)
                || cells.is_empty() && results.is_empty()
            {
                return Err(wrong_route());
            }
            for (target, edit) in cells {
                let Some(&(owner, port)) = expected_cells.next() else {
                    return Err(wrong_route());
                };
                let CellPort::Edge(ObjectRef::Entry(holder), field) = target else {
                    return Err(wrong_route());
                };
                let CellPost::Replace(values) = edit else {
                    return Err(wrong_route());
                };
                if owner != *support
                    || self.port(port) != Some(&EntryPort::Edge(*holder, *field))
                    || !matches!(values.as_slice(), [Some(value)] if independent(value))
                {
                    return Err(wrong_route());
                }
            }
            if !strictly_sorted(results.iter().map(|(slot, _)| slot))
                || !results.iter().all(|(slot, value)| {
                    descriptor.result_supports.get(*slot) == Some(support) && independent(value)
                })
            {
                return Err(wrong_result());
            }
            result_count += results.len();
        }
        if expected_cells.next().is_some() {
            return Err(wrong_route());
        }
        if result_count != descriptor.result_supports.len() {
            return Err(wrong_result());
        }
        Ok(())
    }

    fn validate_lane(
        &self,
        lane: &Lane,
        slots: Option<usize>,
        congruence: &ProjectionCongruence,
    ) -> Result<(), InfrastructureFailure> {
        if matches!(lane, Lane::Bottom) {
            return Ok(());
        }
        let undeclared = || allocation_error("undeclared typed call outcome can return");
        let missing = || allocation_error("typed outcome is missing result descriptors");
        if !lane.is_conjunction() {
            let slots = slots.ok_or_else(undeclared)?;
            return self.validate_flat_lane(
                lane,
                congruence,
                None,
                &mut Vec::new(),
                &mut |product, facts| {
                    let count =
                        self.validate_product(product.components().iter(), slots, facts, false)?;
                    if count == slots {
                        Ok(())
                    } else {
                        Err(missing())
                    }
                },
            );
        }

        let factors = lane.flat_factors();
        let mut path = Vec::new();
        let unguarded = GuardFacts::default();
        for factor in &factors {
            // Local syntax and references stay valid even if another factor
            // makes their simultaneous row unreachable.
            self.validate_flat_lane(factor, congruence, None, &mut path, &mut |product, _| {
                for component in product.components() {
                    if component.support.0 as usize >= self.support_count {
                        return Err(allocation_error("invalid typed support component"));
                    }
                    for post in &component.alternatives {
                        self.validate_post(post, slots.unwrap_or(0), &unguarded)?;
                    }
                }
                Ok(())
            })?;
        }
        let schema = (self.ports, congruence);
        let groups = align_factors(&factors, Some(schema));
        let cursor =
            |group: &[usize]| DecisionCursor::new(group.iter().map(|&index| factors[index]));
        for group in &groups {
            let returns = match group.as_slice() {
                [index] => factors[*index].can_return(),
                _ => cursor(group).can_return(congruence),
            };
            if !returns {
                return Ok(());
            }
        }
        let slots = slots.ok_or_else(undeclared)?;
        let mut total = 0;
        for group in groups {
            let mut expected = None;
            let check_supports = group.len() > 1;
            // Result slots are incidence keys and thus belong to at most one
            // group. Independent paths cross-combine, so each group must
            // contribute a constant number of distinct in-range slots.
            let mut visit = |_: &[Literal], leaves: &[&Lane], facts: &GuardFacts| {
                let components = leaves
                    .iter()
                    .filter_map(|lane| lane.product())
                    .flat_map(Product::components);
                let count = self.validate_product(components, slots, facts, check_supports)?;
                if expected.replace(count).is_some_and(|prior| prior != count) {
                    return Err(missing());
                }
                Ok(())
            };
            cursor(&group).walk(
                congruence,
                group.len(),
                &mut path,
                &mut |_| Ok(None),
                &mut visit,
            )?;
            total += expected.unwrap_or(0);
        }
        if total == slots {
            Ok(())
        } else {
            Err(missing())
        }
    }

    fn validate_flat_lane(
        &self,
        lane: &Lane,
        congruence: &ProjectionCongruence,
        earlier: Option<Predicate>,
        path: &mut Vec<Literal>,
        check: &mut impl FnMut(&Product, &GuardFacts) -> Result<(), InfrastructureFailure>,
    ) -> Result<(), InfrastructureFailure> {
        match lane {
            Lane::Bottom => Ok(()),
            Lane::Returning(product) => {
                let facts = congruence.close(path).ok_or_else(|| {
                    allocation_error("returning typed product under a contradictory guard")
                })?;
                check(product, &facts)
            }
            Lane::Decision(test) => {
                let predicate = test.predicate;
                if !self.guard_predicate(predicate)
                    || earlier.is_some_and(|earlier| earlier >= predicate)
                    || test.no == test.yes
                {
                    return Err(allocation_error("invalid typed guard decision"));
                }
                for (arm, yes) in [(&test.no, false), (&test.yes, true)] {
                    path.push((predicate, yes));
                    self.validate_flat_lane(arm, congruence, Some(predicate), path, check)?;
                    path.pop();
                }
                Ok(())
            }
            Lane::Ordered(_) => Err(allocation_error(
                "unexpected or nested ordered typed factor",
            )),
            Lane::Conjunction(_) | Lane::ReachPrefix(_) => {
                Err(allocation_error("nested typed outcome factors"))
            }
        }
    }

    fn visit_locations(
        &self,
        post: &Post,
        facts: &GuardFacts,
        equivalents: &BTreeMap<CellPort, CellPort>,
        mut visit: impl FnMut(OutputPort) -> bool,
    ) -> Result<(), InfrastructureFailure> {
        if post
            .locations()
            .map(|location| Self::canonical_location(location, facts, equivalents))
            .all(&mut visit)
        {
            Ok(())
        } else {
            Err(allocation_error(
                "simultaneous typed posts update the same location",
            ))
        }
    }

    fn validate_product<'a>(
        &self,
        components: impl Iterator<Item = &'a Component>,
        slots: usize,
        facts: &GuardFacts,
        check_supports: bool,
    ) -> Result<usize, InfrastructureFailure> {
        let mut results = BTreeSet::new();
        let mut supports = BTreeSet::new();
        let mut owners = BTreeMap::new();
        let equivalents = Self::cell_equivalences(self.ports, facts);
        let mut reaches: Vec<(SupportId, &ReachBound)> = Vec::new();
        for component in components {
            if component.support.0 as usize >= self.support_count
                || check_supports && !supports.insert(component.support)
                || component.alternatives.is_empty()
                || !strictly_sorted(&component.alternatives)
            {
                return Err(allocation_error("invalid typed support component"));
            }
            let result_slots: BTreeSet<_> = component.alternatives[0].result_slots().collect();
            for post in &component.alternatives {
                self.validate_post(post, slots, facts)?;
                let mut locations = BTreeSet::new();
                self.visit_locations(post, facts, &equivalents, |location| {
                    locations.insert(location.clone())
                        && owners
                            .insert(location, component.support)
                            .is_none_or(|owner| owner == component.support)
                })?;
                for clause in post.coverage.clauses() {
                    let bound = match &clause.destination {
                        OpaqueDestination::Location(location) => {
                            let location =
                                Self::canonical_location(location.clone(), facts, &equivalents);
                            if owners
                                .insert(location, component.support)
                                .is_some_and(|owner| owner != component.support)
                            {
                                return Err(allocation_error(
                                    "typed uncertainty crosses support ownership",
                                ));
                            }
                            continue;
                        }
                        OpaqueDestination::WritableReach(bound) => bound,
                    };
                    for &root in &bound.roots {
                        if let Some(location) =
                            self.reach_root_location(root, bound.region, facts, &equivalents)
                            && owners
                                .insert(location, component.support)
                                .is_some_and(|owner| owner != component.support)
                        {
                            return Err(allocation_error("typed reach crosses support ownership"));
                        }
                    }
                    if reaches.iter().any(|&(support, earlier)| {
                        support != component.support
                            && earlier
                                .types
                                .iter()
                                .any(|ty| bound.types.binary_search(ty).is_ok())
                            && earlier.roots.iter().any(|&left| {
                                bound.roots.iter().any(|&right| {
                                    self.reach_roots_overlap(
                                        left,
                                        earlier.region,
                                        right,
                                        bound.region,
                                        facts,
                                        &equivalents,
                                    )
                                })
                            })
                    }) {
                        return Err(allocation_error("typed reaches cross support ownership"));
                    }
                    reaches.push((component.support, bound));
                }
                if post.result_slots().collect::<BTreeSet<_>>() != result_slots {
                    return Err(allocation_error(
                        "typed component alternatives disagree on result slots",
                    ));
                }
            }
            for slot in result_slots {
                if !results.insert(slot) {
                    return Err(allocation_error(
                        "typed result appears in more than one component",
                    ));
                }
            }
        }
        for (support, reach) in reaches {
            if owners.iter().any(|(location, &owner)| {
                owner != support
                    && reach.roots.iter().any(|&root| {
                        self.reach_covers_location(root, reach.region, location, facts)
                    })
            }) {
                return Err(allocation_error("typed reach crosses support ownership"));
            }
        }
        Ok(results.len())
    }

    fn reach_root_location(
        &self,
        root: PortId,
        region: ReachKind,
        facts: &GuardFacts,
        equivalents: &BTreeMap<CellPort, CellPort>,
    ) -> Option<OutputPort> {
        let location = match (region, self.port(root)?) {
            (ReachKind::Cell | ReachKind::EntryStructure, EntryPort::Terminal(_)) => {
                OutputPort::Cell(CellPort::Terminal(root))
            }
            (ReachKind::Cell | ReachKind::EntryStructure, EntryPort::Edge(holder, selector)) => {
                let receiver = ObjectRef::Entry(*holder);
                if selector.is_collapsed() {
                    OutputPort::Family(FamilyPort {
                        receiver,
                        selector: *selector,
                    })
                } else {
                    OutputPort::Cell(CellPort::Edge(receiver, *selector))
                }
            }
            (ReachKind::EntryStructure, EntryPort::Wrapper(_) | EntryPort::Immediate(_)) => {
                OutputPort::Binding(ObjectRef::Entry(root))
            }
            (ReachKind::Cell, EntryPort::Wrapper(_) | EntryPort::Immediate(_)) => {
                OutputPort::Cell(CellPort::Slot(Self::own_slot(self.ports, root, facts)?))
            }
            _ => return None,
        };
        Some(Self::canonical_location(location, facts, equivalents))
    }

    fn reach_covers_location(
        &self,
        root: PortId,
        region: ReachKind,
        location: &OutputPort,
        facts: &GuardFacts,
    ) -> bool {
        if region == ReachKind::Cell {
            return false; // The exact root location is already in the owner map.
        }
        let holder = match location {
            OutputPort::Cell(CellPort::Edge(ObjectRef::Entry(holder), _))
            | OutputPort::Family(FamilyPort {
                receiver: ObjectRef::Entry(holder),
                ..
            }) => *holder,
            _ => return false,
        };
        self.reaches_value(root, holder, facts)
    }

    fn reaches_value(&self, root: PortId, value: PortId, facts: &GuardFacts) -> bool {
        let directly_reaches = |value| entry_reaches_value(self.ports, root, value);
        if directly_reaches(value) {
            return true;
        }
        let is_below = |ancestor, descendant| {
            matches!(self.port(ancestor), Some(EntryPort::Value { .. }))
                && entry_reaches_value(self.ports, ancestor, descendant)
        };
        // Walk backwards from the accessed holder. Equality of any ancestor
        // makes all descendants behind its selectors reachable from either name.
        let mut visited = BTreeSet::new();
        let mut pending = Vec::new();
        let mut follow_equal_ancestors = |value, pending: &mut Vec<_>| {
            for (kind, child, parent) in facts.links() {
                if kind != IdentityKind::Allocation {
                    continue;
                }
                if is_below(child, value) && visited.insert(parent) {
                    pending.push(parent);
                }
                if is_below(parent, value) && visited.insert(child) {
                    pending.push(child);
                }
            }
        };
        follow_equal_ancestors(value, &mut pending);
        while let Some(value) = pending.pop() {
            if directly_reaches(value) {
                return true;
            }
            follow_equal_ancestors(value, &mut pending);
        }
        false
    }

    fn reach_roots_overlap(
        &self,
        left: PortId,
        left_region: ReachKind,
        right: PortId,
        right_region: ReachKind,
        facts: &GuardFacts,
        equivalents: &BTreeMap<CellPort, CellPort>,
    ) -> bool {
        let left_location = self.reach_root_location(left, left_region, facts, equivalents);
        let right_location = self.reach_root_location(right, right_region, facts, equivalents);
        if left_location.is_some() && left_location == right_location
            || left_location.as_ref().is_some_and(|location| {
                self.reach_covers_location(right, right_region, location, facts)
            })
            || right_location.as_ref().is_some_and(|location| {
                self.reach_covers_location(left, left_region, location, facts)
            })
        {
            return true;
        }
        match (self.port(left), self.port(right)) {
            (Some(EntryPort::Value { .. }), Some(EntryPort::Value { .. })) => {
                left_region != ReachKind::Cell
                    && right_region != ReachKind::Cell
                    && (self.reaches_value(left, right, facts)
                        || self.reaches_value(right, left, facts))
            }
            _ => left == right && left_region == right_region,
        }
    }

    fn own_slot(ports: &[EntryPort], port: PortId, facts: &GuardFacts) -> Option<ObjectRef> {
        let wrapper = match ports.get(port.0 as usize)? {
            EntryPort::Wrapper(_) => port,
            EntryPort::Immediate(parameter) | EntryPort::Terminal(parameter) => {
                let wrapper = ports
                    .iter()
                    .position(|port| port == &EntryPort::Wrapper(*parameter))?;
                PortId(wrapper as u32)
            }
            _ => return None,
        };
        (facts.meaning(Predicate::Role(wrapper, Role::Slot)) == Some(true))
            .then_some(ObjectRef::Entry(wrapper))
    }

    fn entry_value(&self, port: PortId) -> bool {
        matches!(self.port(port), Some(EntryPort::Value { .. }))
    }

    fn canonical_object(reference: ObjectRef, kind: IdentityKind, facts: &GuardFacts) -> ObjectRef {
        match reference {
            ObjectRef::Entry(port) => ObjectRef::Entry(facts.representative(kind, port)),
            retained => retained,
        }
    }

    fn canonical_cell(cell: CellPort, facts: &GuardFacts) -> CellPort {
        match cell {
            CellPort::Slot(wrapper) => CellPort::Slot(Self::canonical_object(
                wrapper,
                IdentityKind::Wrapper,
                facts,
            )),
            CellPort::Edge(holder, field) => CellPort::Edge(
                Self::canonical_object(holder, IdentityKind::Allocation, facts),
                field,
            ),
            terminal => terminal,
        }
    }

    fn cell_equivalences(ports: &[EntryPort], facts: &GuardFacts) -> BTreeMap<CellPort, CellPort> {
        let mut equivalents = BTreeMap::new();
        let at_entry = |id: PortId| {
            let cell = match ports.get(id.0 as usize)? {
                EntryPort::Terminal(_) => {
                    Self::own_slot(ports, id, facts).map_or(CellPort::Terminal(id), CellPort::Slot)
                }
                EntryPort::Edge(holder, selector) if !selector.is_collapsed() => {
                    CellPort::Edge(ObjectRef::Entry(*holder), *selector)
                }
                EntryPort::Immediate(_) => CellPort::Slot(Self::own_slot(ports, id, facts)?),
                _ => return None,
            };
            Some(Self::canonical_cell(cell, facts))
        };
        if !facts.roles.is_empty() {
            for (index, port) in ports.iter().enumerate() {
                if matches!(port, EntryPort::Terminal(_)) {
                    let id = PortId(index as u32);
                    if let Some(slot @ CellPort::Slot(_)) = at_entry(id) {
                        equivalents.insert(CellPort::Terminal(id), slot);
                    }
                }
            }
        }
        let mut classes = BTreeMap::new();
        for (kind, port, _) in facts.links() {
            if kind != IdentityKind::Cell {
                continue;
            }
            let Some(cell) = at_entry(port) else { continue };
            let class = facts.representative(kind, port);
            let first = classes
                .entry(class)
                .or_insert_with(|| at_entry(class).unwrap_or_else(|| cell.clone()));
            let a = cell_representative(&equivalents, first.clone());
            let b = cell_representative(&equivalents, cell);
            if a < b {
                equivalents.insert(b, a);
            } else if b < a {
                equivalents.insert(a, b);
            }
        }
        equivalents
    }

    fn canonical_cell_location(
        cell: CellPort,
        facts: &GuardFacts,
        equivalents: &BTreeMap<CellPort, CellPort>,
    ) -> CellPort {
        cell_representative(equivalents, Self::canonical_cell(cell, facts))
    }

    fn canonical_location(
        location: OutputPort,
        facts: &GuardFacts,
        equivalents: &BTreeMap<CellPort, CellPort>,
    ) -> OutputPort {
        match location {
            OutputPort::Binding(wrapper) => OutputPort::Binding(Self::canonical_object(
                wrapper,
                IdentityKind::Wrapper,
                facts,
            )),
            OutputPort::Family(mut family) => {
                family.receiver =
                    Self::canonical_object(family.receiver, IdentityKind::Allocation, facts);
                OutputPort::Family(family)
            }
            OutputPort::Cell(cell) => {
                OutputPort::Cell(Self::canonical_cell_location(cell, facts, equivalents))
            }
            result => result,
        }
    }

    fn writable(&self, port: PortId) -> bool {
        let param = match self.port(port) {
            Some(EntryPort::Edge(holder, _)) => return self.writable(*holder),
            Some(
                EntryPort::Wrapper(param)
                | EntryPort::Immediate(param)
                | EntryPort::Terminal(param)
                | EntryPort::Value {
                    parameter: param, ..
                },
            ) => *param,
            None => return false,
        };
        self.parameters.get(param) == Some(&PublicCallParameterAccess::Mutable)
    }

    fn validate_retained_objects(&self, post: &Post, slots: usize) -> bool {
        if !strictly_sorted(post.retained.iter().map(|(reference, _)| reference)) {
            return false;
        }
        post.retained.iter().all(|(reference, witness)| {
            if witness.is_some() != matches!(reference, ObjectRef::Exact(_)) {
                return false;
            }
            match reference {
                ObjectRef::Exact(ExportPort::Result(path)) => {
                    path.slot < slots && path.path.iter().all(|selector| !selector.is_collapsed())
                }
                ObjectRef::Exact(
                    ExportPort::Binding(param) | ExportPort::PrivateTerminal(param),
                ) => *param < self.parameters.len(),
                ObjectRef::Exact(ExportPort::Cell(path) | ExportPort::RetainedSlot(path)) => {
                    path.index < self.parameters.len()
                        && path.path.iter().all(|selector| !selector.is_collapsed())
                }
                ObjectRef::Family(..) => true,
                ObjectRef::RoutedFamily(anchor, _) => {
                    let finite = |path: &[CallField]| {
                        path.iter()
                            .take(path.len().saturating_sub(1))
                            .all(|selector| !selector.is_collapsed())
                    };
                    match anchor {
                        ExportPort::Result(path) => path.slot < slots && finite(&path.path),
                        ExportPort::Binding(_) | ExportPort::PrivateTerminal(_) => false,
                        ExportPort::Cell(path) | ExportPort::RetainedSlot(path) => {
                            path.index < self.parameters.len() && finite(&path.path)
                        }
                    }
                }
                ObjectRef::Entry(_) => false,
            }
        })
    }

    fn validate_post(
        &self,
        post: &Post,
        slots: usize,
        facts: &GuardFacts,
    ) -> Result<(), InfrastructureFailure> {
        let writable_port =
            |port| self.writable(port) && facts.meaning(Predicate::Writable(port)) != Some(false);
        let entry_slot = |wrapper: &ObjectRef| match wrapper {
            ObjectRef::Entry(port) if matches!(self.port(*port), Some(EntryPort::Wrapper(_))) => {
                facts.meaning(Predicate::Role(*port, Role::Slot)) != Some(false)
                    || post
                        .bindings
                        .binary_search_by(|(target, _)| target.cmp(wrapper))
                        .is_ok_and(|index| matches!(post.bindings[index].1, BindingPost::OwnSlot))
            }
            _ => true,
        };
        let object = |reference: &ObjectRef, kind| match reference {
            ObjectRef::Entry(port) => self.identity(
                *port,
                match kind {
                    StorageKind::Wrapper => IdentityKind::Wrapper,
                    StorageKind::Allocation => IdentityKind::Allocation,
                },
            ),
            ObjectRef::Exact(_) | ObjectRef::Family(..) | ObjectRef::RoutedFamily(..) => {
                reference.retained_kind() == Some(kind)
                    && post
                        .retained
                        .binary_search_by(|(key, _)| key.cmp(reference))
                        .is_ok()
            }
        };
        let singleton = |reference: &ObjectRef| !reference.is_family();
        let writable = |reference: &ObjectRef| match reference {
            ObjectRef::Entry(port) => writable_port(*port),
            _ => true,
        };
        let cell = |cell: &CellPort, write: bool| match cell {
            CellPort::Slot(wrapper) => {
                object(wrapper, StorageKind::Wrapper)
                    && entry_slot(wrapper)
                    && (!write || writable(wrapper))
            }
            CellPort::Terminal(port) => {
                matches!(self.port(*port), Some(EntryPort::Terminal(_)))
                    && (!write || writable_port(*port))
            }
            CellPort::Edge(holder, field) => {
                !field.is_collapsed()
                    && object(holder, StorageKind::Allocation)
                    && (!write
                        || writable(holder)
                            && match holder {
                                ObjectRef::Entry(port) => {
                                    !facts.access.iter().any(|(&predicate, &holds)| {
                                        matches!(predicate, Predicate::Writable(edge) if !holds
                                && self.port(edge) == Some(&EntryPort::Edge(*port, *field)))
                                    })
                                }
                                _ => true,
                            })
            }
        };
        let family = |port: &FamilyPort| {
            port.selector.is_collapsed()
                && object(&port.receiver, StorageKind::Allocation)
                && writable(&port.receiver)
        };
        let access = |access: &PathAccess| match &access.derived_from {
            None => true,
            Some(Derivation::Entry(port)) => self.port(*port).is_some(),
            Some(Derivation::Retained(reference)) => {
                matches!(reference.as_ref(), ObjectRef::Exact(_))
                    && object(reference, StorageKind::Wrapper)
            }
        };
        let reach = |bound: &ReachBound, write: bool| {
            !bound.types.is_empty()
                && strictly_sorted(&bound.types)
                && !bound.roots.is_empty()
                && strictly_sorted(&bound.roots)
                && bound
                    .roots
                    .iter()
                    .all(|&port| self.port(port).is_some() && (!write || writable_port(port)))
        };
        let dependencies = |dependencies: &[ReceiverDependency]| {
            strictly_sorted(dependencies)
                && dependencies.iter().all(|dependency| match dependency {
                    ReceiverDependency::Known(receivers) | ReceiverDependency::Graph(receivers) => {
                        !receivers.is_empty()
                            && strictly_sorted(receivers)
                            && receivers
                                .iter()
                                .all(|reference| object(reference, StorageKind::Allocation))
                    }
                    ReceiverDependency::Unresolved(bound) => reach(bound, false),
                    ReceiverDependency::Selection(port) | ReceiverDependency::Carried(port) => {
                        self.entry_value(*port)
                    }
                    ReceiverDependency::SelectionRetained(receiver, _) => {
                        !matches!(receiver, ObjectRef::Entry(_))
                            && object(receiver, StorageKind::Allocation)
                    }
                    ReceiverDependency::SelectionUnknown => true,
                })
        };
        let retained_access = |route: &RetainedRoute| {
            route.access.restriction.is_some()
                && access(&route.access)
                && dependencies(&route.dependencies)
        };
        let value = |value: &ValueRef| {
            let source = match &value.source {
                ValueSource::Allocation(reference) => object(reference, StorageKind::Allocation),
                ValueSource::Scalar(ScalarSource::Independent) => true,
                ValueSource::Scalar(ScalarSource::EntryValue(port)) => self.entry_value(*port),
                ValueSource::Scalar(ScalarSource::Unresolved(ScalarSourceBound::Values(ports))) => {
                    !ports.is_empty()
                        && strictly_sorted(ports)
                        && ports.iter().all(|&port| self.entry_value(port))
                }
                ValueSource::Scalar(ScalarSource::Unresolved(ScalarSourceBound::Reach(bound))) => {
                    reach(bound, false)
                }
            };
            source && access(&value.access) && dependencies(&value.dependencies)
        };
        let contents = |alternatives: &[Option<ValueRef>]| {
            !alternatives.is_empty()
                && strictly_sorted(alternatives)
                && alternatives.iter().flatten().all(value)
        };
        let result = |slot| slot < slots;
        let readable_value = |port| {
            matches!(
                self.port(port),
                Some(EntryPort::Value { .. } | EntryPort::Immediate(_))
            )
        };
        let source_reach = |bound: &ReachBound| {
            reach(bound, false)
                && (bound.region != ReachKind::Cell
                    || bound
                        .roots
                        .iter()
                        .all(|&port| self.identity(port, IdentityKind::Cell)))
        };
        let opaque_sources = |sources: &OpaqueSources| {
            strictly_sorted(&sources.values)
                && sources.values.iter().all(|source| match source {
                    OpaqueSource::Value(port) => readable_value(*port),
                    OpaqueSource::Reach(bound) => source_reach(bound),
                })
                && strictly_sorted(&sources.links)
                && sources.links.iter().all(|&port| {
                    matches!(self.port(port), Some(EntryPort::Wrapper(_)))
                        || self.identity(port, IdentityKind::Cell)
                })
                && strictly_sorted(&sources.dependencies)
                && sources.dependencies.iter().all(|source| match source {
                    OpaqueSource::Value(port) => self.port(*port).is_some(),
                    OpaqueSource::Reach(bound) => source_reach(bound),
                })
                && dependencies(&sources.loans)
        };
        let coverage = match &post.coverage {
            Coverage::Complete => true,
            Coverage::Unresolved(clauses) => {
                !clauses.is_empty()
                    && strictly_sorted(clauses)
                    && clauses.iter().all(|clause| {
                        let valid_destination = match &clause.destination {
                            OpaqueDestination::WritableReach(bound) => {
                                reach(bound, true)
                                    && (bound.region != ReachKind::Cell
                                        || bound.roots.iter().all(|&port| {
                                            matches!(self.port(port), Some(EntryPort::Wrapper(_)))
                                                || self.identity(port, IdentityKind::Cell)
                                        }))
                            }
                            OpaqueDestination::Location(location) => match location {
                                OutputPort::Result(slot) => result(*slot),
                                OutputPort::Binding(wrapper) => {
                                    object(wrapper, StorageKind::Wrapper) && writable(wrapper)
                                }
                                OutputPort::Cell(target) => cell(target, true),
                                OutputPort::Family(port) => family(port),
                            },
                        };
                        valid_destination
                            && access(&clause.access)
                            && opaque_sources(&clause.sources)
                    })
            }
        };
        let valid = coverage
            && self.validate_retained_objects(post, slots)
            && strictly_sorted(post.bindings.iter().map(|(target, _)| target))
            && post.bindings.iter().all(|(target, binding)| {
                object(target, StorageKind::Wrapper)
                    && writable(target)
                    && match binding {
                        BindingPost::OwnSlot => singleton(target),
                        BindingPost::Link(source, route) => {
                            object(source, StorageKind::Wrapper) && retained_access(route)
                        }
                        BindingPost::Projected(target, route) => {
                            !matches!(target, CellPort::Slot(_))
                                && cell(target, false)
                                && retained_access(route)
                        }
                    }
            })
            && strictly_sorted(post.cells.iter().map(|(target, _)| target))
            && post.cells.iter().all(|(target, payload)| {
                cell(target, true)
                    && match payload {
                        CellPost::Replace(payload) => match target {
                            CellPort::Slot(wrapper) | CellPort::Edge(wrapper, _) => {
                                singleton(wrapper) && contents(payload)
                            }
                            CellPort::Terminal(_) => contents(payload),
                        },
                        CellPost::WeakJoin(payload) => contents(payload),
                    }
            })
            && strictly_sorted(post.families.iter().map(|(port, _)| port))
            && post.families.iter().all(|(port, edit)| {
                family(port)
                    && match edit {
                        FamilyPost::Extend(members) => {
                            !members.is_empty()
                                && strictly_sorted(members.iter().map(|(member, _)| member))
                                && members.iter().all(|(member, _)| value(member))
                        }
                        FamilyPost::ReplaceAll(members) => {
                            singleton(&port.receiver)
                                && strictly_sorted(members.iter().map(|(member, _)| member))
                                && members.iter().all(|(member, _)| value(member))
                        }
                    }
            })
            && strictly_sorted(post.results.iter().map(|(slot, _)| slot))
            && post
                .results
                .iter()
                .all(|(slot, payload)| result(*slot) && value(payload));
        if valid {
            Ok(())
        } else {
            Err(allocation_error(
                "invalid typed postcondition shape or reference",
            ))
        }
    }
}

pub(super) fn entry_reaches_value(ports: &[EntryPort], root: PortId, value: PortId) -> bool {
    let port = |id: PortId| ports.get(id.0 as usize);
    let Some(EntryPort::Value { parameter, path }) = port(value) else {
        return false;
    };
    match port(root) {
        Some(EntryPort::Value {
            parameter: from,
            path: prefix,
        }) => from == parameter && path.starts_with(prefix),
        Some(EntryPort::Wrapper(root) | EntryPort::Immediate(root) | EntryPort::Terminal(root)) => {
            root == parameter
        }
        Some(EntryPort::Edge(holder, selector)) => {
            matches!(port(*holder),
                Some(EntryPort::Value { parameter: from, path: prefix })
                    if from == parameter && path.strip_prefix(&prefix[..])
                        .is_some_and(|relative| relative.first() == Some(selector)))
        }
        None => false,
    }
}

fn cell_representative(equivalents: &BTreeMap<CellPort, CellPort>, cell: CellPort) -> CellPort {
    let Some(mut representative) = equivalents.get(&cell) else {
        return cell;
    };
    while let Some(next) = equivalents.get(representative) {
        representative = next;
    }
    representative.clone()
}
