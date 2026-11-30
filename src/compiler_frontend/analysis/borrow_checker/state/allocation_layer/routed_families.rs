//! Backing identity and live counterpart lookup for routed call families.

use super::super::layout::OrderKey;
use super::super::{BorrowState, CutKey};
use super::identity::{AllocBase, AllocId, AllocKey, AllocTable, CellId};
use crate::compiler_frontend::public_call_summary::{CallResultPath, typed};
use std::collections::BTreeMap;
use std::ops::ControlFlow;

enum CallRoute<'a> {
    Export(&'a typed::ExportPort),
    Location(&'a typed::OutputPort),
    Reach(typed::ReachKind, &'a [typed::PortId]),
}

#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(super) struct CallRoutes {
    exports: BTreeMap<typed::ExportPort, AllocId>,
    locations: BTreeMap<typed::OutputPort, AllocId>,
    reaches: Vec<(typed::ReachKind, Box<[typed::PortId]>, AllocId)>,
}

const _: () = assert!(
    size_of::<CallRoutes>()
        == size_of::<BTreeMap<typed::ExportPort, AllocId>>()
            + size_of::<BTreeMap<typed::OutputPort, AllocId>>()
            + size_of::<Vec<(typed::ReachKind, Box<[typed::PortId]>, AllocId)>>()
);

/// Keyed roots use the same physical overlap relation without enlarging
/// the buckets that ordinary call routes use.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(super) struct AuthoredCallRoutes(BTreeMap<(AllocId, CutKey), AllocId>);

impl CallRoutes {
    fn get(&self, route: &CallRoute<'_>) -> Option<AllocId> {
        match route {
            CallRoute::Export(anchor) => self.exports.get(*anchor).copied(),
            CallRoute::Location(location) => self.locations.get(*location).copied(),
            CallRoute::Reach(region, roots) => self.reaches.iter().find_map(|(r, ports, id)| {
                (r == region && ports.as_ref() == *roots).then_some(*id)
            }),
        }
    }

    fn insert(&mut self, route: CallRoute<'_>, root: AllocId) {
        match route {
            CallRoute::Export(anchor) => {
                self.exports.insert(anchor.clone(), root);
            }
            CallRoute::Location(location) => {
                self.locations.insert(location.clone(), root);
            }
            CallRoute::Reach(region, roots) => {
                self.reaches.push((region, roots.into(), root));
            }
        }
    }

    fn roots(&self) -> impl Iterator<Item = AllocId> + '_ {
        self.exports
            .values()
            .chain(self.locations.values())
            .copied()
            .chain(self.reaches.iter().map(|(_, _, id)| *id))
    }

    #[cfg(test)]
    pub(super) fn test_name(&self, root: AllocId) -> String {
        if let Some((anchor, _)) = self.exports.iter().find(|(_, id)| **id == root) {
            return format!("export({anchor:?})");
        }
        if let Some((location, _)) = self.locations.iter().find(|(_, id)| **id == root) {
            return format!("opaque({location:?})");
        }
        if let Some((region, ports, _)) = self.reaches.iter().find(|(_, _, id)| *id == root) {
            return format!("opaque({region:?}, {ports:?})");
        }
        unreachable!("every routed root is interned by its anchor")
    }
}

impl AllocTable {
    fn routed_call_id(
        &mut self,
        order: OrderKey,
        error: bool,
        ty: u32,
        route: CallRoute<'_>,
    ) -> AllocId {
        let backing = self.base_id(AllocBase::TypedCallFamily(order, error, ty), false);
        let routes = self.call_routes.entry(backing).or_default();
        if let Some(root) = routes.get(&route) {
            return root;
        }
        let root = AllocId(self.infos.len() as u32);
        routes.insert(route, root);
        self.base_id(AllocBase::RoutedCall(backing, root), false)
    }

    fn authored_opaque_route_id(
        &mut self,
        order: OrderKey,
        error: bool,
        key: CutKey,
        ty: u32,
    ) -> AllocId {
        let backing = self.base_id(AllocBase::TypedCallFamily(order, error, ty), false);
        // An empty plain bucket still marks live call-family incidence. Its
        // layout, root ordering and absence tests remain unchanged.
        self.call_routes.entry(backing).or_default();
        let routes = &mut self.authored_call_routes.get_or_insert_default().0;
        if let Some(&root) = routes.get(&(backing, key)) {
            return root;
        }
        let root = AllocId(self.infos.len() as u32);
        routes.insert((backing, key), root);
        self.base_id(AllocBase::RoutedCall(backing, root), false)
    }

    fn authored_call_roots(&self, backing: AllocId) -> impl Iterator<Item = AllocId> + '_ {
        self.authored_call_routes.iter().flat_map(move |routes| {
            routes
                .0
                .range((backing, CutKey(0))..=(backing, CutKey(u32::MAX)))
                .map(|(_, &root)| root)
        })
    }

    #[cfg(test)]
    pub(super) fn test_call_route_name(&self, backing: AllocId, root: AllocId) -> String {
        if let Some(routes) = &self.authored_call_routes
            && let Some(((.., key), _)) = routes.0.iter().find(|(_, id)| **id == root)
        {
            return format!("authored-opaque({key:?})");
        }
        self.call_routes[&backing].test_name(root)
    }

    pub(super) fn call_family_backing(&self, id: AllocId) -> Option<AllocId> {
        match self.base(id) {
            AllocBase::RoutedCall(backing, _) => Some(backing),
            base @ AllocBase::TypedCallFamily(..) => self.index.get(&AllocKey::Base(base)).copied(),
            _ => None,
        }
    }

    pub(super) fn call_family_paths_may_share(
        &self,
        mut left: AllocId,
        mut right: AllocId,
    ) -> bool {
        if left == right {
            return true;
        }
        if self.call_routes.is_empty()
            || !self
                .call_family_backing(left)
                .is_some_and(|backing| self.call_family_backing(right) == Some(backing))
        {
            return false;
        }
        // Lazy children overlap only at matching selector paths. The path is a
        // coordinate for the original child, even if a binding still holds it
        // after its parent cell has been overwritten.
        loop {
            match (self.parent(left), self.parent(right)) {
                (None, None) => return true,
                (Some((a, x)), Some((b, y))) if x == y => {
                    left = a;
                    right = b;
                }
                _ => return false,
            }
        }
    }

    fn corresponding_child(&mut self, id: AllocId, root: AllocId) -> AllocId {
        if let Some((parent, key)) = self.parent(id) {
            let parent = self.corresponding_child(parent, root);
            self.child(parent, key)
        } else {
            root
        }
    }
}

impl BorrowState {
    pub(in super::super::super) fn opaque_call_id(
        &self,
        order: OrderKey,
        error: bool,
        scope: u32,
        ty: u32,
    ) -> AllocId {
        self.layer
            .table
            .borrow_mut()
            .base_id(AllocBase::OpaqueCall(order, error, scope, ty), false)
    }

    pub(in super::super::super) fn opaque_route_id(
        &self,
        order: OrderKey,
        error: bool,
        destination: &typed::OpaqueDestination,
        ty: u32,
    ) -> AllocId {
        if let typed::OpaqueDestination::Location(typed::OutputPort::Result(slot)) = destination {
            return self.routed_call_family_id(
                order,
                error,
                &typed::ExportPort::Result(CallResultPath {
                    slot: *slot,
                    path: Vec::new(),
                }),
                ty,
            );
        }
        let anchor = match destination {
            typed::OpaqueDestination::Location(location) => CallRoute::Location(location),
            // The type filter is not a route coordinate: the family key
            // already carries the type below these roots and region.
            typed::OpaqueDestination::WritableReach(bound) => {
                CallRoute::Reach(bound.region, &bound.roots)
            }
        };
        self.layer
            .table
            .borrow_mut()
            .routed_call_id(order, error, ty, anchor)
    }

    pub(in super::super::super) fn authored_opaque_route_id(
        &self,
        order: OrderKey,
        error: bool,
        key: CutKey,
        ty: u32,
    ) -> AllocId {
        self.layer
            .table
            .borrow_mut()
            .authored_opaque_route_id(order, error, key, ty)
    }

    pub(in super::super::super) fn routed_call_family_id(
        &self,
        order: OrderKey,
        error: bool,
        anchor: &typed::ExportPort,
        ty: u32,
    ) -> AllocId {
        self.layer
            .table
            .borrow_mut()
            .routed_call_id(order, error, ty, CallRoute::Export(anchor))
    }

    pub(in super::super::super) fn typed_call_family_id(
        &self,
        order: OrderKey,
        error: bool,
        ty: u32,
    ) -> AllocId {
        self.layer
            .table
            .borrow_mut()
            .base_id(AllocBase::TypedCallFamily(order, error, ty), false)
    }

    pub(in super::super::super) fn is_routed_call_family(&self, id: AllocId) -> bool {
        id != AllocId::EMPTY
            && matches!(
                self.layer.table.borrow().base(id),
                AllocBase::RoutedCall(..)
            )
    }

    pub(super) fn visit_call_family_incidence(
        &self,
        id: AllocId,
        each: &mut impl FnMut((AllocId, AllocId)) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        let backing = self.layer.table.borrow().call_family_backing(id);
        if let Some(backing) = backing
            && backing != id
        {
            // Incidence only. The overlap query still checks selectors and views.
            each((backing, backing))?;
        }
        ControlFlow::Continue(())
    }

    /// Expand real mutations to the same original child path in other live views.
    /// The shared interner can also contain names from other flow states, which
    /// are not evidence that the corresponding route exists on this path.
    pub(super) fn overlapping_call_family_holders(
        &self,
        table: &mut AllocTable,
        holder: AllocId,
        into: &mut Vec<AllocId>,
    ) {
        let Some(backing) = table.call_family_backing(holder) else {
            return;
        };
        let source_base = table.base(holder);
        let first = into.len();
        let candidates = table
            .call_routes
            .get(&backing)
            .into_iter()
            .flat_map(CallRoutes::roots)
            .chain(table.authored_call_roots(backing))
            .chain(std::iter::once(backing));
        for root in candidates {
            let base = table.base(root);
            if base != source_base
                && (self.layer.has_base_rows(base)
                    || self.layer.held_rows().iter().any(|row| {
                        let mut present = false;
                        row.visit_allocations(|id| {
                            present |= id != AllocId::EMPTY && table.base(id) == base;
                        });
                        present
                    }))
            {
                into.push(root);
            }
        }
        // Do not require a prior read to have interned a lazy counterpart.
        // An explicit address can still retain that child after its original
        // parent field has acquired an explicit replacement.
        for counterpart in &mut into[first..] {
            *counterpart = table.corresponding_child(holder, *counterpart);
        }
    }

    pub(super) fn overlapping_projected_cells(&self, cells: &[CellId]) -> Vec<CellId> {
        // The sorted address set puts projected cells after slots.
        if !matches!(cells.last(), Some(CellId::Projected(..))) {
            return Vec::new();
        }
        let mut table = self.layer.table.borrow_mut();
        if table.call_routes.is_empty() {
            return Vec::new();
        }
        let mut holders = Vec::new();
        let mut overlaps = Vec::new();
        for &cell in cells {
            if let CellId::Projected(holder, key) = cell {
                self.overlapping_call_family_holders(&mut table, holder, &mut holders);
                overlaps.extend(holders.drain(..).map(|id| CellId::Projected(id, key)));
            }
        }
        overlaps.sort_unstable();
        overlaps.dedup();
        overlaps.retain(|cell| cells.binary_search(cell).is_err());
        overlaps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_routes_distinguish_cuts_without_changing_plain_route_interning() {
        let result = typed::OpaqueDestination::Location(typed::OutputPort::Result(0));
        let anchor = typed::ExportPort::Result(CallResultPath {
            slot: 0,
            path: Vec::new(),
        });
        let plain = BorrowState::new_uninitialized(0);
        let plain_id = plain.opaque_route_id(6, false, &result, 9);
        let backing = plain.typed_call_family_id(6, false, 9);
        let table = plain.layer.table.borrow();
        let routes = &table.call_routes[&backing];
        assert_eq!(
            routes.exports.iter().collect::<Vec<_>>(),
            [(&anchor, &plain_id)]
        );
        assert!(routes.locations.is_empty() && routes.reaches.is_empty());
        assert!(table.authored_call_routes.is_none());
        assert_eq!(table.call_routes.len(), 1);
        assert_eq!(table.infos.len(), 2);

        let authored = BorrowState::new_uninitialized(0);
        let left = authored.authored_opaque_route_id(6, false, CutKey(0), 9);
        let right = authored.authored_opaque_route_id(6, false, CutKey(1), 9);
        assert_eq!(left, plain_id);
        assert_ne!(left, right);
        assert_eq!(
            authored.authored_opaque_route_id(6, false, CutKey(0), 9),
            left
        );
        assert!(authored.alloc_paths_may_share(&[left], &[], &[right], &[]));
        assert!(!authored.alloc_paths_share_view(&[left], &[], &[right], &[]));
        assert_eq!(
            authored
                .layer
                .table
                .borrow()
                .authored_call_roots(backing)
                .collect::<Vec<_>>(),
            [left, right]
        );
    }
}
