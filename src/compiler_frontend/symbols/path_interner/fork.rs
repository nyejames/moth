//! Module-local path forks over one immutable base.
//!
//! WHAT: snapshots the live builder into a reusable shared base, then lets each worker intern
//!       children of base paths and of its own local nodes without cloning the full table.
//! WHY:  parallel workers must share inherited source paths by numeric identity while keeping
//!       their own append-only suffix, mirroring the string-table fork pattern.

use super::NonUtf8PathComponent;
use super::builder::{PathInternError, PathInternerBuilder, PathNode};
use super::frozen::{PathTable, PathTableBase};
use super::id::PathId;
use super::remap::PathIdRemap;
use crate::compiler_frontend::instrumentation::{
    FrontendCounter, add_frontend_counter, increment_frontend_counter, record_path_table_copy,
};
use crate::compiler_frontend::symbols::string_interning::{
    FrozenStringTable, StringId, StringIdRemap, StringTable, StringTableResolver,
};
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

type PathLookup = FxHashMap<(PathId, StringId), PathId>;

/// One immutable path prefix and the reusable reverse-lookup layers issued with it.
#[derive(Debug)]
struct PathInternerBase {
    table: Arc<PathTableBase>,
    lookup_layers: Box<[Arc<PathLookup>]>,
}

impl PathInternerBase {
    fn child(&self, key: &(PathId, StringId)) -> Option<PathId> {
        self.lookup_layers
            .iter()
            .rev()
            .find_map(|layer| layer.get(key).copied())
    }
}

/// Reusable source for cheap module-local path forks that all share one inherited prefix.
#[derive(Debug, Clone)]
pub struct PathInternerForkSource {
    base: Arc<PathInternerBase>,
}

impl PathInternerForkSource {
    /// Construct a standalone empty path fork for callers that do not participate in a
    /// boundary path table.
    pub fn empty() -> PathInternerFork {
        let table = PathTable::new().shared_base();
        Self::new(table, Vec::new()).fork_for_module()
    }

    pub(super) fn new(table: Arc<PathTableBase>, lookup_layers: Vec<Arc<PathLookup>>) -> Self {
        Self {
            base: Arc::new(PathInternerBase {
                table,
                lookup_layers: lookup_layers.into_boxed_slice(),
            }),
        }
    }

    /// Return the number of inherited path nodes shared by every fork.
    pub fn base_len(&self) -> usize {
        self.base.table.len()
    }

    /// Create one worker delta that starts with an empty local suffix.
    pub fn fork_for_module(&self) -> PathInternerFork {
        PathInternerFork {
            base: Arc::clone(&self.base),
            base_len: self.base.table.len(),
            nodes: Vec::new(),
            depths: Vec::new(),
            lookup: FxHashMap::default(),
        }
    }
}

/// A module-local path delta plus the inherited prefix length used at merge time.
///
/// Worker `PathId`s below the base length equal the builder's IDs. Local IDs continue after the
/// prefix in append order. A fork never freezes into its own identity domain; deltas merge into
/// the root builder before the consuming freeze.
#[derive(Debug)]
pub struct PathInternerFork {
    base: Arc<PathInternerBase>,
    base_len: usize,
    nodes: Vec<PathNode>,
    depths: Vec<u32>,
    lookup: PathLookup,
}

impl PathInternerFork {
    /// Construct an empty standalone fork for callers outside a boundary merge.
    pub fn empty() -> Self {
        PathInternerForkSource::empty()
    }
    /// Return the inherited prefix length this fork was created from.
    pub fn base_len(&self) -> usize {
        self.base_len
    }

    /// Return the total number of addressable nodes, including the inherited prefix.
    pub fn len(&self) -> usize {
        self.base_len + self.nodes.len()
    }

    /// Return whether the numeric index is addressable by this fork's inherited and local rows.
    ///
    /// This proves range only, not provenance: an independent domain can reuse the same index
    /// with different path components. Cross-domain ownership requires the issuing string table.
    pub fn contains(&self, path: PathId) -> bool {
        path.index() < self.len()
    }

    /// Return the number of worker-local nodes interned after the inherited prefix.
    pub(crate) fn local_len(&self) -> usize {
        self.nodes.len()
    }

    /// Borrow one worker-local node by its suffix offset.
    pub(super) fn local_node(&self, offset: usize) -> PathNode {
        self.nodes[offset]
    }

    /// Build a fork carrying an explicit local node list, for merge-ordering tests only.
    ///
    /// Production forks append only parent-linked nodes in index order, so a malformed delta
    /// cannot arise from interning. This constructor fabricates one to prove the merge reports
    /// a typed error instead of indexing unmapped suffix rows.
    #[cfg(test)]
    pub(super) fn with_local_nodes_for_test(base_len: usize, nodes: Vec<PathNode>) -> Self {
        let table = Arc::new(PathTableBase::from_parts(
            vec![
                PathNode {
                    parent: None,
                    component: StringId::from_index(0),
                };
                base_len
            ],
            vec![0; base_len],
        ));
        Self {
            base: Arc::new(PathInternerBase {
                table,
                lookup_layers: Vec::new().into_boxed_slice(),
            }),
            base_len,
            depths: vec![0; nodes.len()],
            nodes,
            lookup: FxHashMap::default(),
        }
    }

    /// Return the parent path, or `None` for the root.
    pub fn parent(&self, path: PathId) -> Option<PathId> {
        let index = path.index();
        if index < self.base_len {
            return self.base.table.node(index)?.parent;
        }
        self.nodes[index - self.base_len].parent
    }

    /// Return the parent path, or `None` for the root and for foreign IDs.
    pub fn try_parent(&self, path: PathId) -> Option<PathId> {
        let index = path.index();
        if index < self.base_len {
            return self.base.table.node(index)?.parent;
        }
        self.nodes.get(index - self.base_len)?.parent
    }

    /// Return the final component, or `None` for the root path.
    pub fn component(&self, path: PathId) -> Option<StringId> {
        if path == PathId::ROOT {
            return None;
        }
        let index = path.index();
        if index < self.base_len {
            return Some(self.base.table.node(index)?.component);
        }
        Some(self.nodes[index - self.base_len].component)
    }

    /// Return the final component, or `None` for the root and for foreign IDs.
    pub fn try_component(&self, path: PathId) -> Option<StringId> {
        if path == PathId::ROOT {
            return None;
        }
        let index = path.index();
        if index < self.base_len {
            return Some(self.base.table.node(index)?.component);
        }
        Some(self.nodes.get(index - self.base_len)?.component)
    }

    /// Return the number of components in `path`.
    pub fn depth(&self, path: PathId) -> u32 {
        let index = path.index();
        if index < self.base_len {
            return self
                .base
                .table
                .depth(index)
                .expect("path ID is addressable");
        }
        self.depths[index - self.base_len]
    }

    /// Return the depth, or `None` when `path` was not issued by this fork.
    pub fn try_depth(&self, path: PathId) -> Option<u32> {
        let index = path.index();
        if index < self.base_len {
            return self.base.table.depth(index);
        }
        self.depths.get(index - self.base_len).copied()
    }

    /// Return whether `path` descends from `prefix` without allocating.
    pub fn starts_with(&self, path: PathId, prefix: PathId) -> bool {
        let path_depth = self.depth(path);
        let prefix_depth = self.depth(prefix);

        if prefix_depth > path_depth {
            return false;
        }

        let mut current = path;

        for _ in 0..(path_depth - prefix_depth) {
            current = self
                .parent(current)
                .expect("a non-root path must carry a parent");
        }

        current == prefix
    }

    /// Return whether `path` ends with `suffix` without allocating.
    pub fn ends_with(&self, path: PathId, suffix: PathId) -> bool {
        let path_depth = self.depth(path);
        let suffix_depth = self.depth(suffix);
        if suffix_depth > path_depth {
            return false;
        }

        let mut path_cursor = path;
        let mut suffix_cursor = suffix;

        for _ in 0..suffix_depth {
            if self.component(path_cursor) != self.component(suffix_cursor) {
                return false;
            }

            path_cursor = self
                .parent(path_cursor)
                .expect("a non-root path must carry a parent");
            suffix_cursor = self
                .parent(suffix_cursor)
                .expect("a non-root path must carry a parent");
        }

        true
    }

    /// Fill `scratch` with `path`'s components in forward order and return that slice.
    pub fn resolve_components<'a>(
        &self,
        path: PathId,
        scratch: &'a mut Vec<StringId>,
    ) -> &'a [StringId] {
        scratch.clear();

        let mut current = path;
        let mut remaining = self.depth(path);

        while remaining > 0 {
            scratch.push(
                self.component(current)
                    .expect("a non-root path must carry a component"),
            );
            current = self
                .parent(current)
                .expect("a non-root path must carry a parent");
            remaining -= 1;
        }

        debug_assert_eq!(current, PathId::ROOT);
        scratch.reverse();
        scratch
    }

    /// Render a path with portable forward-slash separators.
    pub fn render_portable(
        &self,
        path: PathId,
        string_table: &StringTable,
        scratch: &mut Vec<StringId>,
    ) -> String {
        self.render_portable_with(path, string_table, scratch)
    }

    /// Render a path using immutable strings after the identity freeze boundary.
    pub fn render_portable_frozen(
        &self,
        path: PathId,
        string_table: &FrozenStringTable,
        scratch: &mut Vec<StringId>,
    ) -> String {
        self.render_portable_with(path, string_table, scratch)
    }

    fn render_portable_with<T: StringTableResolver + ?Sized>(
        &self,
        path: PathId,
        string_table: &T,
        scratch: &mut Vec<StringId>,
    ) -> String {
        let components = self.resolve_components(path, scratch);
        super::render_portable_components(components, string_table)
    }

    /// Render a path as a native `PathBuf` by pushing each resolved component.
    pub fn render_native(
        &self,
        path: PathId,
        string_table: &StringTable,
        scratch: &mut Vec<StringId>,
    ) -> PathBuf {
        self.render_native_with(path, string_table, scratch)
    }

    /// Render a native path using immutable strings after the freeze boundary.
    pub fn render_native_frozen(
        &self,
        path: PathId,
        string_table: &FrozenStringTable,
        scratch: &mut Vec<StringId>,
    ) -> PathBuf {
        self.render_native_with(path, string_table, scratch)
    }

    fn render_native_with<T: StringTableResolver + ?Sized>(
        &self,
        path: PathId,
        string_table: &T,
        scratch: &mut Vec<StringId>,
    ) -> PathBuf {
        let components = self.resolve_components(path, scratch);
        super::render_native_components(components, string_table)
    }

    pub(crate) fn existing_child(&self, parent: PathId, component: StringId) -> Option<PathId> {
        let key = (parent, component);
        self.lookup
            .get(&key)
            .copied()
            .or_else(|| self.base.child(&key))
    }

    /// Intern one component below `parent`, reusing an existing child when present.
    ///
    /// `None` reports authored exhaustion of the compact path-node domain.
    pub fn try_intern_child(&mut self, parent: PathId, component: StringId) -> Option<PathId> {
        if let Some(existing) = self.existing_child(parent, component) {
            return Some(existing);
        }
        #[cfg(test)]
        if super::test_exhaustion::forced_exhaustion() {
            // Test-only: a new node is rejected while every lookup above kept reusing its
            // already-interned identity, so tests exercise exactly the allocation boundary.
            return None;
        }

        let parent_depth = self.depth(parent);
        let child_depth = parent_depth.checked_add(1)?;
        let child = PathId::try_from_index(self.base_len + self.nodes.len())?;

        self.nodes.push(PathNode {
            parent: Some(parent),
            component,
        });
        self.depths.push(child_depth);
        self.lookup.insert((parent, component), child);
        Some(child)
    }

    /// Walk already-interned components onto `ROOT` without allocating the identity.
    ///
    /// WHAT: interns one `PathId` for an explicit component slice, reusing existing children.
    /// WHY: tokenizer and dependency producers collect `StringId` components before interning;
    ///      this is the single component-walk owner for those rows so callers never rebuild
    ///      component vectors as an intermediate identity.
    /// `None` reports authored exhaustion of the compact path-node domain.
    pub fn try_intern_components(&mut self, components: &[StringId]) -> Option<PathId> {
        let mut path = PathId::ROOT;
        for component in components {
            path = self.try_intern_child(path, *component)?;
        }
        Some(path)
    }

    /// Walk the interned components of `suffix` onto `prefix` without allocating the identity.
    ///
    /// Caller-owned `scratch` carries the forward component walk. `None` reports authored
    /// exhaustion of the compact path-node domain.
    pub fn try_join(
        &mut self,
        prefix: PathId,
        suffix: PathId,
        scratch: &mut Vec<StringId>,
    ) -> Option<PathId> {
        self.resolve_components(suffix, scratch);

        // The component walk borrows only the caller scratch, so interning below can reuse the
        // collected suffix without holding the fork borrow across the loop.
        let mut joined = prefix;

        for &component in scratch.iter() {
            joined = self.try_intern_child(joined, component)?;
        }

        Some(joined)
    }

    /// Intern a filesystem path using the exact component semantics of the path table.
    pub fn try_intern_filesystem_path(
        &mut self,
        path: &Path,
        string_table: &mut StringTable,
    ) -> Result<PathId, PathInternError> {
        let mut logical_path = PathId::ROOT;

        for component in path.components() {
            let component_str = component.as_os_str().to_str().ok_or_else(|| {
                PathInternError::NonUtf8(NonUtf8PathComponent {
                    path: path.to_path_buf(),
                })
            })?;
            let component_id = string_table.intern(component_str);
            logical_path = self
                .try_intern_child(logical_path, component_id)
                .ok_or(PathInternError::TableFull)?;
        }

        Ok(logical_path)
    }

    /// Intern a portable forward-slash path without changing its exact separator spelling.
    pub fn try_intern_portable_path(
        &mut self,
        spelling: &str,
        string_table: &mut StringTable,
    ) -> Result<PathId, PathInternError> {
        if spelling.is_empty() {
            return Ok(PathId::ROOT);
        }

        let mut path = PathId::ROOT;

        for component in spelling.split('/') {
            let component_id = string_table.intern(component);
            path = self
                .try_intern_child(path, component_id)
                .ok_or(PathInternError::TableFull)?;
        }

        Ok(path)
    }
    /// Snapshot this fork's full table into a reusable source for sub-forks.
    ///
    /// The inherited prefix stays shared; only this fork's producer-local suffix is added to
    /// the immutable base.
    pub fn fork_source(&self) -> PathInternerForkSource {
        let table = if self.nodes.is_empty() {
            Arc::clone(&self.base.table)
        } else {
            self.base
                .table
                .snapshot_with_suffix(&self.nodes, &self.depths)
        };
        let mut lookup_layers = self.base.lookup_layers.to_vec();
        if !self.lookup.is_empty() {
            lookup_layers.push(Arc::new(self.lookup.clone()));
        }
        PathInternerForkSource::new(table, lookup_layers)
    }

    /// Capture this fork's table while sharing its inherited immutable prefix.
    ///
    /// The returned table owns only a copy of this producer's local delta, so it can outlive the
    /// fork without duplicating source-registration paths.
    pub fn shared_table(&self) -> PathTable {
        PathTable::from_shared_parts(
            Arc::clone(&self.base.table),
            self.nodes.clone(),
            self.depths.clone(),
        )
    }

    /// Snapshot this fork's complete path table for standalone consumers.
    ///
    /// Tests and direct table consumers can request a flat owned table. Production diagnostic
    /// capture uses [`Self::shared_table`] instead.
    pub fn snapshot_table(&self) -> PathTable {
        let node_rows = self.len();
        let copied_bytes = node_rows
            .saturating_mul(std::mem::size_of::<PathNode>())
            .saturating_add(node_rows.saturating_mul(std::mem::size_of::<u32>()));
        record_path_table_copy(node_rows, copied_bytes);
        let mut nodes = Vec::with_capacity(node_rows);
        let mut depths = Vec::with_capacity(node_rows);
        self.base.table.copy_into(&mut nodes, &mut depths);
        nodes.extend_from_slice(&self.nodes);
        depths.extend_from_slice(&self.depths);
        PathTable::from_parts(nodes, depths)
    }

    /// Fork this identity domain into a mutable builder without copying its shared prefix.
    pub(crate) fn fork_path_builder(&self) -> PathInternerBuilder {
        PathInternerBuilder::from_shared_parts(
            self.shared_table(),
            self.base.lookup_layers.to_vec(),
            self.lookup.clone(),
        )
    }

    /// Merge one sub-fork delta (forked from this fork's snapshot) into this fork.
    ///
    /// WHAT: re-interns each sub-fork-local node through this fork's lookup so independently
    ///       interned complete paths collapse to one module-local `PathId`.
    /// WHY: file-preparation chunks fork from one module-local snapshot and merge back before
    ///      the module delta merges into the boundary builder. String components are rewritten
    ///      through `string_remap` first, mirroring the boundary merge. Merge order is the
    ///      caller's canonical chunk order.
    pub fn merge_delta_from(
        &mut self,
        delta: &PathInternerFork,
        string_remap: &StringIdRemap,
    ) -> Result<PathIdRemap, PathInternError> {
        let delta_base_len = delta.base_len();
        if delta_base_len > self.len() || delta_base_len > delta.len() {
            return Err(PathInternError::BaseMismatch {
                base_len: delta_base_len,
                destination_len: self.len(),
                delta_len: delta.len(),
            });
        }

        // The claimed base rows must be structurally equivalent to the destination rows they
        // replace; a mismatch would remap valid IDs onto silently different paths.
        for index in 0..delta_base_len {
            let Some(expected) = PathId::try_from_index(index) else {
                return Err(PathInternError::BaseMismatch {
                    base_len: delta_base_len,
                    destination_len: self.len(),
                    delta_len: delta.len(),
                });
            };
            if self.try_parent(expected) != delta.try_parent(expected)
                || self.try_component(expected) != delta.try_component(expected)
                || self.try_depth(expected) != delta.try_depth(expected)
            {
                return Err(PathInternError::BaseMismatch {
                    base_len: delta_base_len,
                    destination_len: self.len(),
                    delta_len: delta.len(),
                });
            }
        }
        // A rejected malformed delta must leave no counter trace, so every local parent
        // link is validated before any counter increments or the fork is extended.
        let local_len = delta.local_len();
        for offset in 0..local_len {
            let node = delta.local_node(offset);
            let Some(parent) = node.parent else {
                return Err(PathInternError::BaseMismatch {
                    base_len: delta_base_len,
                    destination_len: self.len(),
                    delta_len: delta.len(),
                });
            };
            let parent_index = parent.index();
            if parent_index >= delta_base_len && parent_index - delta_base_len >= offset {
                // A delta parent must precede its child in node-index order; a forward
                // or self reference would index unmapped suffix rows.
                return Err(PathInternError::BaseMismatch {
                    base_len: delta_base_len,
                    destination_len: self.len(),
                    delta_len: delta.len(),
                });
            }
        }

        increment_frontend_counter(FrontendCounter::PathDeltaMergeCalls);
        let mut mapped_suffix = Vec::with_capacity(local_len);
        let mut is_identity = true;
        let mut non_identity_entries = 0usize;
        for offset in 0..local_len {
            let old_index = delta_base_len + offset;
            let node = delta.local_node(offset);
            let Some(parent) = node.parent else {
                return Err(PathInternError::BaseMismatch {
                    base_len: delta_base_len,
                    destination_len: self.len(),
                    delta_len: delta.len(),
                });
            };
            let parent_index = parent.index();
            let remapped_parent = if parent_index < delta_base_len {
                parent
            } else {
                let parent_offset = parent_index - delta_base_len;
                if parent_offset >= offset {
                    // A delta parent must precede its child in node-index order; a forward or
                    // self reference would index unmapped suffix rows.
                    return Err(PathInternError::BaseMismatch {
                        base_len: delta_base_len,
                        destination_len: self.len(),
                        delta_len: delta.len(),
                    });
                }
                mapped_suffix
                    .get(parent_offset)
                    .copied()
                    .ok_or(PathInternError::BaseMismatch {
                        base_len: delta_base_len,
                        destination_len: self.len(),
                        delta_len: delta.len(),
                    })?
            };
            let remapped_component = string_remap.get(node.component);
            let merged = self
                .try_intern_child(remapped_parent, remapped_component)
                .ok_or(PathInternError::TableFull)?;
            if merged.index() != old_index {
                is_identity = false;
                non_identity_entries += 1;
            }
            mapped_suffix.push(merged);
        }
        add_frontend_counter(FrontendCounter::PathDeltaEntriesScanned, local_len);
        if is_identity {
            increment_frontend_counter(FrontendCounter::PathDeltaIdentityRemaps);
        } else {
            increment_frontend_counter(FrontendCounter::PathDeltaNonIdentityRemaps);
            add_frontend_counter(
                FrontendCounter::PathDeltaNonIdentityEntries,
                non_identity_entries,
            );
        }
        Ok(PathIdRemap::new(delta_base_len, mapped_suffix, is_identity))
    }
    /// Re-intern a complete foreign path table into this fork.
    ///
    /// The source and destination tables may belong to different project/package boundaries, so
    /// no numeric `PathId` is copied. Components are resolved through the source string table and
    /// interned into the destination table before each parent-linked node is appended or reused.
    /// The returned full remap can then rewrite every retained path payload in the foreign context.
    pub(crate) fn remap_table_from_strings(
        &mut self,
        source_table: &PathTable,
        source_strings: &impl StringTableResolver,
        destination_strings: &mut StringTable,
    ) -> Option<PathIdRemap> {
        let mut mapped = Vec::with_capacity(source_table.len());
        for index in 0..source_table.len() {
            let old = PathId::try_from_index(index)?;
            if old == PathId::ROOT {
                mapped.push(PathId::ROOT);
                continue;
            }
            let parent = source_table.try_parent(old)?;
            let remapped_parent = *mapped.get(parent.index())?;
            let component = source_table.try_component(old)?;
            let component = destination_strings.intern(source_strings.try_resolve(component)?);
            let remapped = self.try_intern_child(remapped_parent, component)?;
            mapped.push(remapped);
        }
        Some(PathIdRemap::from_full(mapped))
    }

    /// Re-intern only the selected foreign paths below an explicit destination mount.
    ///
    /// WHAT: maps each required source path and its ancestors, leaving every other source table
    ///       row untouched.
    /// WHY: a foreign closure's issuing table can retain mounts inherited from earlier imports.
    ///      Re-interning the whole table repeats those inherited domains in every requester and
    ///      grows path identity through a provider chain.
    pub(crate) fn remap_selected_table_from_strings_below(
        &mut self,
        mount: PathId,
        required_paths: &[PathId],
        source_table: &PathTable,
        source_strings: &impl StringTableResolver,
        destination_strings: &mut StringTable,
    ) -> Option<PathIdRemap> {
        let mut mapped = FxHashMap::default();
        mapped.insert(PathId::ROOT, PathId::ROOT);
        // One reusable scratch buffer keeps the ancestor walk iterative. Re-entering this method
        // for one path at a time would consume one native stack frame per component and can
        // overflow on a valid deep route.
        let mut missing = Vec::new();
        for &path in required_paths {
            missing.clear();
            let mut current = path;
            while current != PathId::ROOT && !mapped.contains_key(&current) {
                missing.push(current);
                current = source_table.try_parent(current)?;
            }
            // Begin at the mount or the already-mapped ancestor found by the walk above,
            // then carry each newly interned destination down the missing segment chain.
            let mut destination_parent = if current == PathId::ROOT {
                mount
            } else {
                *mapped.get(&current)?
            };
            while let Some(child) = missing.pop() {
                let component = source_table.try_component(child)?;
                let component = destination_strings.intern(source_strings.try_resolve(component)?);
                destination_parent = self.try_intern_child(destination_parent, component)?;
                mapped.insert(child, destination_parent);
            }
        }
        Some(PathIdRemap::from_sparse(mapped))
    }
}
