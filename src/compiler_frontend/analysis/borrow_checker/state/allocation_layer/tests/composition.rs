use super::super::{
    BorrowState, Coverage, ValueKind, remap_dependencies, remap_value_alternatives,
};
use super::bindings::BindingTarget;
use super::graph::EdgeEnd;
use super::identity::{AllocId, CellId, WrapperAge};
use super::publication::{ObservationRoute, normalize_observation};
use super::sharing::{SharingRow, ordered_pair};
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

impl BorrowState {
    pub(in super::super::super) fn independent_test_state(&self) -> Self {
        let mut state = self.clone();
        state.layer.table = Rc::new(RefCell::new(self.layer.table.borrow().clone()));
        state
    }

    pub(in super::super::super) fn canonical_test_edge_rows(
        &self,
        map: impl Fn(AllocId) -> AllocId,
    ) -> Vec<String> {
        let layer = &self.layer;
        let mut rows = vec![format!("locals {:?}", self.locals)];
        for edge in layer.edges.iter() {
            rows.push(format!(
                "edge {:?} {:?} {:?} {} {}",
                map(edge.holder),
                edge.key,
                map(edge.held),
                edge.writable,
                edge.single
            ));
        }
        for (slot, values) in &layer.bound {
            for value in values {
                rows.push(format!(
                    "bound {slot:?} {:?} {}",
                    map(value.id),
                    !value.writable
                ));
            }
        }
        for (&cell, values) in &layer.contents {
            let mut values = values.clone();
            remap_value_alternatives(&mut values, &map);
            rows.push(format!(
                "cell {:?} {values:?}",
                cell.remap(|slot| slot, &map)
            ));
        }
        for row in &layer.wrappers {
            let mut row = row.clone();
            row.alts.remap(|mut alt| {
                if let BindingTarget::Projected(holder, key) = alt.target {
                    alt.target = BindingTarget::Projected(map(holder), key);
                }
                alt
            });
            for (cell, deps) in &mut row.routes {
                *cell = cell.remap(|slot| slot, &map);
                remap_dependencies(deps, &map);
            }
            row.routes.sort_unstable();
            rows.push(format!("wrapper {row:?}"));
        }
        for entry in layer.observations.values() {
            let mut entry = entry.clone();
            for value in &mut entry.values {
                value.id = map(value.id);
            }
            for view in &mut entry.views {
                *view = map(*view);
            }
            remap_value_alternatives(&mut entry.alternatives, &map);
            normalize_observation(&mut entry);
            rows.push(format!("observation {entry:?}"));
            if let Some(occurrences) = layer.observation_occurrences(entry.local) {
                let mut occurrences = occurrences.to_vec();
                for row in &mut occurrences {
                    row.remap(&mut &map);
                }
                occurrences.sort_unstable();
                occurrences.dedup();
                rows.push(format!(
                    "observation occurrences {} {occurrences:?}",
                    entry.local
                ));
            }
        }
        for &(local, id) in &layer.detached {
            rows.push(format!("detached {local} {:?}", map(id)));
        }
        for &(view, member) in &layer.sharing.members {
            rows.push(format!("member {:?} {:?}", map(view), map(member)));
        }
        for (&(holder, key), children) in &layer.sharing.projections {
            for &child in children {
                rows.push(format!(
                    "projection {:?} {key:?} {:?}",
                    map(holder),
                    map(child)
                ));
            }
        }
        for &(slot, view) in &layer.sharing.bindings {
            rows.push(format!("view {slot:?} {:?}", map(view)));
        }
        for &(a, b, share) in layer.sharing.pairs.iter() {
            rows.push(format!("pair {:?} {share}", ordered_pair(map(a), map(b))));
        }
        rows.sort_unstable();
        rows
    }

    pub(in super::super::super) fn assert_allocation_incidence(&self) {
        let mut value_users = BTreeSet::new();
        let mut derivation_users = BTreeSet::new();
        for (owner, local) in self.locals.iter().enumerate() {
            value_users.extend(local.value_roots.iter_ones().map(|root| (root, owner)));
            derivation_users.extend(
                local
                    .derived_from_roots
                    .iter_ones()
                    .map(|root| (root, owner)),
            );
        }
        assert_eq!(self.value_root_users, value_users);
        assert_eq!(self.derivation_users, derivation_users);

        let table = self.layer.table.borrow();
        let mut children = BTreeSet::new();
        let mut incoming = BTreeSet::new();
        let mut bases = FxHashMap::<_, BTreeSet<_>>::default();
        for edge in self.layer.edges.iter() {
            let group = (edge.holder, edge.key);
            bases
                .entry(table.base(edge.holder))
                .or_default()
                .insert(group);
            if edge.held != AllocId::EMPTY {
                incoming.insert((edge.held, edge.holder, edge.key));
                bases
                    .entry(table.base(edge.held))
                    .or_default()
                    .insert(group);
            }
            for (mut id, end) in [(edge.holder, EdgeEnd::Holder), (edge.held, EdgeEnd::Held)] {
                while id != AllocId::EMPTY
                    && let Some((parent, _)) = table.parent(id)
                {
                    if !children.insert((parent, end, id)) {
                        break;
                    }
                    id = parent;
                }
            }
        }
        assert_eq!(self.layer.edges.children, children);
        assert_eq!(self.layer.edges.incoming, incoming);
        assert_eq!(self.layer.edges.by_base, bases);
        let pairs = &self.layer.sharing.pairs;
        let expected_pairs: BTreeSet<_> = pairs
            .iter()
            .filter_map(|&(left, right, shares)| (shares && left != right).then_some((right, left)))
            .collect();
        assert_eq!(pairs.positive_by_right, expected_pairs);
        assert_eq!(
            self.layer.sharing.member_views,
            self.layer
                .sharing
                .members
                .iter()
                .map(|&(view, id)| (id, view))
                .collect(),
        );
        let mut sharing = BTreeMap::<_, BTreeSet<_>>::new();
        let mut sharing_row = |row, ids: &[AllocId]| {
            for &id in ids {
                if id != AllocId::EMPTY {
                    sharing.entry(table.base(id)).or_default().insert(row);
                }
            }
        };
        for &(view, member) in &self.layer.sharing.members {
            sharing_row(SharingRow::Member(view, member), &[view, member]);
        }
        for (&(holder, key), children) in &self.layer.sharing.projections {
            for &child in children {
                sharing_row(SharingRow::Projection(holder, key, child), &[holder, child]);
            }
        }
        for &(slot, view) in &self.layer.sharing.bindings {
            sharing_row(SharingRow::Binding(slot, view), &[view]);
        }
        for &(a, b, _) in pairs.iter() {
            sharing_row(SharingRow::Pair(a, b), &[a, b]);
        }
        assert_eq!(self.layer.sharing.by_base, sharing);
        let detached = self
            .layer
            .detached
            .iter()
            .filter(|&&(_, holder)| holder != AllocId::EMPTY)
            .map(|&(owner, holder)| (table.base(holder), owner, holder))
            .collect();
        assert_eq!(self.layer.detached_by_base, detached);
        let expected_routes: BTreeMap<_, _> = self
            .layer
            .observations
            .keys()
            .map(|&local| {
                let address = self.resolve_cells(local);
                let mut routes = BTreeSet::new();
                if address.coverage == Coverage::Complete {
                    for &cell in address.cells() {
                        routes.insert(match cell {
                            CellId::Slot(slot) => ObservationRoute::Slot(slot),
                            CellId::Projected(_, selector) => ObservationRoute::Selector(selector),
                        });
                    }
                } else {
                    routes.insert(ObservationRoute::Incomplete);
                }
                (local, routes)
            })
            .collect();
        assert_eq!(self.layer.observation_routes, expected_routes);
        let expected_reverse = expected_routes
            .iter()
            .flat_map(|(&local, routes)| routes.iter().map(move |&route| (route, local)))
            .collect();
        assert_eq!(self.layer.observations_by_route, expected_reverse);

        let mut observations = BTreeSet::new();
        for (&local, row) in &self.layer.observations {
            let mut add = |id| {
                if id != AllocId::EMPTY {
                    observations.insert((table.base(id), local));
                }
            };
            for value in &row.values {
                add(value.id);
            }
            for &id in &row.views {
                add(id);
            }
            let occurrences = self
                .layer
                .observation_occurrences(local)
                .unwrap_or_default();
            for occurrence in occurrences {
                if let Some(view) = occurrence.view {
                    add(view);
                }
            }
            for alternative in row
                .alternatives
                .iter()
                .chain(occurrences.iter().map(|row| &row.value))
            {
                if let ValueKind::Allocation(value) = alternative.kind {
                    add(value.id);
                }
                for dep in &alternative.deps {
                    for &id in dep.entries.as_slice() {
                        add(id);
                    }
                }
            }
        }
        assert_eq!(self.layer.observations_by_base, observations);
        let bounds = self
            .layer
            .bound
            .iter()
            .flat_map(|(&slot, rows)| {
                let table = &*table;
                rows.iter()
                    .filter(|value| value.id != AllocId::EMPTY)
                    .map(move |value| (table.base(value.id), slot))
            })
            .collect();
        assert_eq!(self.layer.bound_by_base, bounds);
        let mut wrappers = BTreeSet::new();
        for row in &self.layer.wrappers {
            let mut add = |id| {
                if id != AllocId::EMPTY {
                    wrappers.insert((table.base(id), row.wrapper));
                }
            };
            for alt in row.alts.as_slice() {
                if let BindingTarget::Projected(holder, _) = alt.target {
                    add(holder);
                }
            }
            for (cell, deps) in &row.routes {
                if let CellId::Projected(holder, _) = *cell {
                    add(holder);
                }
                for dep in deps {
                    for &id in dep.entries.as_slice() {
                        add(id);
                    }
                }
            }
        }
        assert_eq!(self.layer.wrappers_by_base, wrappers);
        let wrapper_rows = self.layer.wrappers.iter();
        let mut expected_users = BTreeSet::new();
        let mut expected_slots = BTreeSet::new();
        for row in wrapper_rows {
            for alt in row.alts.as_slice() {
                let link = match alt.target {
                    BindingTarget::Link(target) => Some(target),
                    _ => None,
                };
                for target in [
                    link,
                    alt.origin.map(|origin| origin.wrapper),
                    alt.origin.and_then(|origin| origin.owner),
                ]
                .into_iter()
                .flatten()
                {
                    expected_users.insert((target, row.wrapper));
                }
            }
            if row.wrapper.age == WrapperAge::Current
                && row.has_slot()
                && let Some(roots) = &row.slot_roots
            {
                expected_slots.extend(roots.iter_ones().map(|root| (root, row.wrapper.local)));
            }
        }
        assert_eq!(expected_users, self.layer.wrapper_users);
        assert_eq!(expected_slots, self.layer.slot_root_users);
        assert_eq!(
            self.layer.route_rows,
            self.layer
                .wrappers
                .iter()
                .filter(|row| !row.routes.is_empty())
                .count()
        );
        let mut cells = FxHashMap::<_, BTreeSet<_>>::default();
        for (&cell, values) in &self.layer.contents {
            let holder = match cell {
                CellId::Projected(holder, _) => Some(holder),
                CellId::Slot(_) => None,
            };
            let stored = values.iter().filter_map(|value| match value.kind {
                ValueKind::Allocation(stored) => Some(stored.id),
                _ => None,
            });
            let dependencies = values
                .iter()
                .flat_map(|value| &value.deps)
                .flat_map(|dependency| dependency.entries.as_slice().iter().copied());
            for id in holder
                .into_iter()
                .chain(stored)
                .chain(dependencies)
                .filter(|&id| id != AllocId::EMPTY)
            {
                cells.entry(table.base(id)).or_default().insert(cell);
            }
        }
        assert_eq!(cells, self.layer.cells_by_base);
        let value_roots = self
            .locals
            .iter()
            .enumerate()
            .flat_map(|(local, row)| row.value_roots.iter_ones().map(move |root| (root, local)))
            .collect::<BTreeSet<_>>();
        let derivation = self
            .locals
            .iter()
            .enumerate()
            .flat_map(|(local, row)| {
                row.derived_from_roots
                    .iter_ones()
                    .map(move |root| (root, local))
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(value_roots, self.value_root_users);
        assert_eq!(derivation, self.derivation_users);
    }
}
