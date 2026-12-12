//! Allocation and occurrence-graph copying.

use super::super::{BorrowState, merge_alternatives};
use super::AllocationLayer;
use super::graph::Edge;
use super::identity::{AllocBase, AllocId, AllocKey, AllocTable, CellId, FieldKey};
use super::places::ResolvedPlace;
use super::sharing::ordered_pair;
use rustc_hash::{FxHashMap, FxHashSet};

impl AllocationLayer {
    /// Name a source node reached by a lazy path from the nodes already in this copy.
    fn copied_path(
        &self,
        table: &mut AllocTable,
        copies: &mut FxHashMap<AllocId, AllocId>,
        site: AllocId,
        id: AllocId,
    ) -> Option<AllocId> {
        if let Some(&copy) = copies.get(&id) {
            return Some(copy);
        }
        let (parent, key) = table.parent(id)?;
        if !self.edges.group(parent, key).is_empty() {
            return None;
        }
        let copy_parent = self.copied_path(table, copies, site, parent)?;
        let copy = if table.singular(site) {
            table.copied_node(site, id, table.singular(id))
        } else {
            table.child(copy_parent, key)
        };
        copies.insert(id, copy);
        Some(copy)
    }

    fn copy_edges(
        &self,
        table: &mut AllocTable,
        sources: impl IntoIterator<Item = (AllocId, AllocId)>,
        site: AllocId,
        copied: &mut Vec<Edge>,
    ) {
        let singular = table.singular(site);
        let mut copies: FxHashMap<_, _> = sources.into_iter().collect();
        let mut pending: Vec<_> = self.edges.iter().collect();
        loop {
            let before = pending.len();
            pending.retain(|edge| {
                let Some(holder) = self.copied_path(table, &mut copies, site, edge.holder) else {
                    return true;
                };
                let held = if edge.held == AllocId::EMPTY {
                    AllocId::EMPTY
                } else if let Some(id) = self.copied_path(table, &mut copies, site, edge.held) {
                    id
                } else {
                    let id = if singular {
                        table.copied_node(site, edge.held, table.singular(edge.held))
                    } else {
                        table.child(holder, edge.key)
                    };
                    copies.insert(edge.held, id);
                    id
                };
                copied.push(Edge {
                    holder,
                    key: edge.key,
                    held,
                    writable: true,
                    single: edge.single && table.singular(holder),
                });
                false
            });
            if pending.len() == before {
                break;
            }
        }

        // A stored alias can discover a node before its lazy parent is reachable. Retain
        // that lazy route as well, including intermediate nodes with no group of their own.
        let mut parents: Vec<_> = copies
            .keys()
            .filter_map(|&id| table.parent(id))
            .filter_map(|(parent, key)| self.edges.group(parent, key).is_empty().then_some(parent))
            .collect();
        parents.sort_unstable();
        parents.dedup();
        for parent in parents {
            self.copied_path(table, &mut copies, site, parent);
        }
        for (&source, &held) in &copies {
            if let Some((parent, key)) = table.parent(source)
                && let Some(&holder) = copies.get(&parent)
                && self.edges.group(parent, key).is_empty()
            {
                copied.push(Edge {
                    holder,
                    key,
                    held,
                    writable: true,
                    single: false,
                });
            }
        }

        if singular {
            return;
        }

        // A repeated site and collapsed element paths name multiple graphs. Once a
        // group is explicit, retain the implicit child for alternatives that did not
        // record it. This applies to nested holders too, including wholly lazy arms.
        let base = table.base(site);
        let prior_instance = self.edges.iter().any(|edge| {
            table.base(edge.holder) == base
                || (edge.held != AllocId::EMPTY && table.base(edge.held) == base)
        }) || self
            .bound
            .values()
            .flatten()
            .any(|value| value.id != AllocId::EMPTY && table.base(value.id) == base)
            || self
                .projected_holders()
                .any(|holder| table.base(holder) == base);
        let mut distinct = FxHashSet::default();
        if !prior_instance && copies.values().all(|&id| distinct.insert(id)) {
            return;
        }
        let mut groups: Vec<_> = copied.iter().map(|edge| (edge.holder, edge.key)).collect();
        groups.extend(self.edges.iter().filter_map(|edge| {
            (table.base(edge.holder) == base).then_some((edge.holder, edge.key))
        }));
        groups.sort_unstable();
        groups.dedup();
        for (holder, key) in groups {
            copied.push(Edge {
                holder,
                key,
                held: table.child(holder, key),
                writable: true,
                single: false,
            });
        }
    }

    /// Traverse occurrences rather than source IDs. A copied private path never acquires its
    /// neighbour's alternatives; a pair witness carries only its own common suffix route.
    fn copy_correlated_edges(
        &self,
        table: &mut AllocTable,
        site: AllocId,
        root: AllocId,
        view: AllocId,
        copied: &mut Vec<Edge>,
    ) {
        struct Route {
            copy: AllocId,
            ids: Vec<AllocId>,
            views: Vec<AllocId>,
            children: Vec<(FieldKey, Option<usize>)>,
        }
        let ids = self.members_or_self(view).collect();
        let mut routes = vec![Route {
            copy: root,
            ids,
            views: vec![view],
            children: Vec::new(),
        }];
        let exact = table.singular(root);
        let mut copied_exact = FxHashMap::default();
        if exact
            && let [source] = routes[0].ids.as_slice()
            && table.singular(*source)
        {
            copied_exact.insert(*source, 0_usize);
        }
        let mut index = 0;
        while index < routes.len() {
            let route = &routes[index];
            let mut keys = Vec::new();
            // Include lazy ancestors of explicit holders and held allocations. A referenced
            // lazy child can share with another branch without ever having an explicit edge.
            for &source in &route.ids {
                for edge in self.edges.iter() {
                    for mut next in [edge.holder, edge.held] {
                        if next == AllocId::EMPTY || !self.covers(table, source, next) {
                            continue;
                        }
                        while let Some((parent, key)) = table.parent(next) {
                            if parent == source {
                                keys.push(key);
                                break;
                            }
                            next = parent;
                        }
                    }
                    if edge.holder == source {
                        keys.push(edge.key);
                    }
                }
            }
            for &view in &route.views {
                keys.extend(self.sharing.projected_by(view).map(|(key, _)| key));
            }
            keys.sort_unstable();
            keys.dedup();
            for key in keys {
                let route = &routes[index];
                let views = self.project_views(table, &route.ids, &route.views, key);
                let mut ids = Vec::new();
                if views.is_empty() {
                    for &source in &route.ids {
                        self.project_members(table, source, key, &mut ids);
                    }
                } else {
                    for &view in &views {
                        ids.extend(self.members_or_self(view));
                    }
                }
                ids.sort_unstable();
                ids.dedup();
                let identical = match ids.as_slice() {
                    [source] if exact && table.singular(*source) => Some(*source),
                    _ => None,
                };
                let existing = identical.and_then(|source| {
                    copied_exact.get(&source).copied().filter(|&offset| {
                        let earlier = &routes[offset].views;
                        let left = if views.is_empty() {
                            std::slice::from_ref(&source)
                        } else {
                            &views
                        };
                        let right = if earlier.is_empty() {
                            std::slice::from_ref(&source)
                        } else {
                            earlier
                        };
                        left.iter().all(|&left| {
                            right.iter().all(|&right| {
                                left == right
                                    || matches!(table.base(left), AllocBase::CallRowView(..))
                                        && table.base(left) == table.base(right)
                                        && self.sharing.possible_pair(left, right).is_none()
                            })
                        })
                    })
                });
                let child = if let Some(offset) = existing {
                    Some(offset)
                } else if ids.is_empty() {
                    None
                } else {
                    let node = table.child(route.copy, key);
                    let offset = routes.len();
                    if let Some(id) = identical {
                        copied_exact.entry(id).or_insert(offset);
                    }
                    routes.push(Route {
                        copy: node,
                        ids,
                        views,
                        children: Vec::new(),
                    });
                    Some(offset)
                };
                routes[index].children.push((key, child));
            }
            index += 1;
        }

        let mut occurrences: FxHashMap<AllocId, Vec<usize>> = FxHashMap::default();
        let mut views: FxHashMap<AllocId, Vec<usize>> = FxHashMap::default();
        for (index, route) in routes.iter().enumerate() {
            for &id in &route.ids {
                occurrences.entry(id).or_default().push(index);
            }
            for &view in &route.views {
                views.entry(view).or_default().push(index);
            }
        }
        let mut candidates = FxHashSet::default();
        for nodes in occurrences.values() {
            for (index, &left) in nodes.iter().enumerate() {
                for &right in &nodes[index + 1..] {
                    candidates.insert((left, right));
                }
            }
        }
        for &(left, right, _) in self.sharing.pairs.iter().filter(|row| row.2) {
            if let (Some(left), Some(right)) = (views.get(&left), views.get(&right)) {
                for &left in left {
                    for &right in right {
                        if left != right {
                            candidates.insert((left.min(right), left.max(right)));
                        }
                    }
                }
            }
        }
        let mut candidates: Vec<_> = candidates.into_iter().collect();
        candidates.sort_unstable();
        let mut witnesses = FxHashMap::default();
        let mut at_route = vec![Vec::new(); routes.len()];
        for (left, right) in candidates {
            let (a, b) = (&routes[left], &routes[right]);
            let left_views = if a.views.is_empty() { &a.ids } else { &a.views };
            let right_views = if b.views.is_empty() { &b.ids } else { &b.views };
            if !left_views.iter().any(|&a| {
                right_views
                    .iter()
                    .any(|&b| self.views_may_share(table, a, b, true))
            }) {
                continue;
            }
            let (a, b) = ordered_pair(a.copy, b.copy);
            let witness = table.intern(AllocKey::CopyPair(site, a, b), table.base(site), false);
            witnesses.insert((left, right), witness);
            at_route[left].push(witness);
            at_route[right].push(witness);
        }
        let mut edge = |holder, key, held, single| {
            copied.push(Edge {
                holder,
                key,
                held,
                writable: true,
                single,
            });
        };
        for route in &routes {
            for &(key, child) in &route.children {
                if let Some(child) = child {
                    edge(route.copy, key, routes[child].copy, false);
                    for &witness in &at_route[child] {
                        edge(route.copy, key, witness, false);
                    }
                } else {
                    edge(route.copy, key, AllocId::EMPTY, true);
                }
            }
        }
        for ((left, right), witness) in witnesses.iter().map(|(&pair, &id)| (pair, id)) {
            for &(key, a) in &routes[left].children {
                let Ok(index) = routes[right]
                    .children
                    .binary_search_by_key(&key, |&(key, _)| key)
                else {
                    continue;
                };
                let b = routes[right].children[index].1;
                let matched = match (a, b) {
                    (Some(a), Some(b)) => witnesses.get(&(a.min(b), a.max(b))).copied(),
                    _ => None,
                };
                edge(witness, key, matched.unwrap_or(AllocId::EMPTY), false);
            }
        }
    }
}

impl BorrowState {
    /// Copy every recorded relationship into fresh writable storage.
    ///
    /// Acyclic evaluations name each possible source graph separately. A loop site uses
    /// selector paths instead of source-derived identities: copying an earlier iteration's
    /// value must not generate another identity for the same allocation site.
    pub(in super::super::super) fn copy_alloc_graph(
        &mut self,
        source: &ResolvedPlace,
        site: AllocId,
    ) -> Vec<AllocId> {
        let sources = source.ids.as_slice();
        if sources.is_empty() || self.layer.edges.is_empty() {
            return Vec::new();
        }
        let correlated = !source.views.is_empty()
            || (!self.layer.sharing.projections.is_empty()
                && self.alloc_reaches_where(
                    &self.layer.table.borrow(),
                    sources,
                    false,
                    |table, current| {
                        self.layer
                            .sharing
                            .projections
                            .keys()
                            .any(|&(holder, _)| self.layer.covers(table, current, holder))
                    },
                ));
        let mut table = self.layer.table.borrow_mut();
        let singular = table.singular(site);
        let mut copied = Vec::new();
        let mut roots = Vec::new();
        if correlated {
            let views = if source.views.is_empty() {
                sources
            } else {
                &source.views
            };
            for &view in views {
                let source_key = if singular { view } else { site };
                let base = table.base(site);
                let root =
                    table.intern(AllocKey::CopiedOccurrence(site, source_key), base, singular);
                self.layer
                    .copy_correlated_edges(&mut table, site, root, view, &mut copied);
                roots.push(root);
            }
            roots.dedup();
        } else if singular {
            for &source in sources {
                let root = table.copied_node(site, source, true);
                self.layer
                    .copy_edges(&mut table, [(source, root)], root, &mut copied);
                roots.push(root);
            }
        } else {
            self.layer.copy_edges(
                &mut table,
                sources.iter().map(|&source| (source, site)),
                site,
                &mut copied,
            );
            roots.push(site);
        }
        drop(table);
        if copied.is_empty() {
            return Vec::new();
        }
        if !singular {
            // A previous iteration's graph may still be reachable. Its summary gained edges.
            self.invalidate_detachments();
        }
        copied.sort_unstable_by_key(Edge::sort_key);
        for group in copied.chunk_by(|a, b| a.holder == b.holder && a.key == b.key) {
            let first = group[0];
            // Lookup loans are not copied. The copied key protects the copied referent.
            if first.key == FieldKey::MapKey {
                let cell = CellId::Projected(first.holder, first.key);
                let mut keys = self.layer.contents(cell).to_vec();
                merge_alternatives(
                    &mut keys,
                    group
                        .iter()
                        .filter(|edge| edge.held != AllocId::EMPTY)
                        .map(Edge::value_alternative),
                );
                self.layer.set_contents(cell, keys);
            }
            for &edge in group {
                self.layer.insert_edge(edge, false);
            }
        }
        roots
    }
}
