//! Boundary-wide source-origin side table for prepared module sources.
//!
//! WHAT: owns the immutable, remap-free mapping from each physical `SourceId` in one project or
//!       package compilation boundary to its owning `StableModuleOriginIdentity`. The graph-owned
//!       canonical-path lookup builds the table once, and prepared modules share an `Arc` handle
//!       instead of retaining independent row copies.
//! WHY: canonical public type projection needs to resolve a nominal declaration's defining source
//!      file to its graph-owned stable module origin. Sharing one table preserves that per-source
//!      fact across every module in the same boundary while keeping source identity single-owned.
//!      The table carries no `StringId` values, so it requires no remap during string-table
//!      fork/merge.
//!
//! Boundary: this table is a semantic side table, not a topology owner. It is populated from the
//! existing graph/source-index ownership and adds no filesystem scan, longest-prefix ownership
//! guess or parallel topology table. A physical source record outside the current graph's owned
//! set has an explicit `None` entry; it is not directly defined public export material and does not
//! participate in active-root origin projection. The compilation-root record is not physical and
//! is rejected as an internal error rather than assigned a module origin.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::paths::module_roots::ModuleRootTable;
use crate::compiler_frontend::semantic_identity::{
    ModuleRootRole, StableModuleOriginIdentity, StableOwnedSourceIdentity,
};
use crate::compiler_frontend::source::{SourceDatabase, SourceId};

use rustc_hash::FxHashMap;

use std::path::PathBuf;

/// Immutable boundary-wide side table mapping each physical source identity to its owning stable
/// module origin.
///
/// The table is dense over physical sources in `SourceDatabase::iter()` order. The synthetic
/// compilation-root identity is intentionally absent and is rejected by [`Self::origin_for`].
///
/// The table is immutable after construction and remap-free by construction:
/// `StableModuleOriginIdentity` carries only owned `String` values and a `ModuleRootRole`,
/// never `StringId` or `PathId`, so string-table fork/merge does not touch it. One
/// `Arc<SourceModuleOriginTable>` is built per project or source-package boundary and shared by
/// its prepared modules; single-file compilation uses a separate synthetic table.
pub(crate) struct SourceModuleOriginTable {
    origins: Vec<Option<StableModuleOriginIdentity>>,
    owned_sources: Vec<Option<StableOwnedSourceIdentity>>,
    synthetic: bool,
}

impl SourceModuleOriginTable {
    /// Build one shared table for a project or source-package compilation boundary from the
    /// graph-owned source-origin lookup.
    ///
    /// Each physical source identity is mapped to its owning origin by looking up its canonical OS
    /// path in `origin_by_canonical_path`. Files not present in the lookup (for example,
    /// source-package files outside a project module graph) map to `None` and are not an error:
    /// they are not directly defined public exports and do not participate in active-root origin
    /// projection.
    pub(crate) fn from_graph_ownership(
        source_files: &SourceDatabase,
        origin_by_canonical_path: &FxHashMap<PathBuf, StableModuleOriginIdentity>,
    ) -> Self {
        let origins = source_files
            .iter()
            .map(|identity| {
                identity
                    .canonical_os_path
                    .as_ref()
                    .and_then(|canonical_path| origin_by_canonical_path.get(&**canonical_path))
                    .cloned()
            })
            .collect();

        let owned_sources = vec![None; source_files.iter().count()];
        Self {
            origins,
            owned_sources,
            synthetic: false,
        }
    }

    /// Attach the source identities already owned by the graph's source index.
    pub(crate) fn with_owned_sources(
        mut self,
        source_files: &SourceDatabase,
        sources: &FxHashMap<PathBuf, StableOwnedSourceIdentity>,
    ) -> Self {
        self.owned_sources = source_files
            .iter()
            .map(|slot| {
                slot.canonical_os_path
                    .as_ref()
                    .and_then(|path| sources.get(&**path))
                    .cloned()
            })
            .collect();
        self
    }

    pub(crate) fn owned_source_for(
        &self,
        source_id: SourceId,
    ) -> Result<Option<&StableOwnedSourceIdentity>, InfrastructureFailure> {
        self.origin_for(source_id)?;
        Ok(self.owned_sources[source_id
            .physical_index()
            .expect("validated physical source")]
        .as_ref())
    }

    /// Seed the table for single-file compilation with the selected source's synthetic origin.
    ///
    /// The compilation root is not a physical source and is intentionally not included.
    pub(crate) fn from_synthetic_origin(
        source_files: &SourceDatabase,
        origin: &StableModuleOriginIdentity,
    ) -> Self {
        let origins = source_files.iter().map(|_| Some(origin.clone())).collect();

        let owned_sources = vec![None; source_files.iter().count()];
        Self {
            origins,
            owned_sources,
            synthetic: true,
        }
    }

    pub(crate) fn is_synthetic(&self) -> bool {
        self.synthetic
    }

    /// A flattened unit publishes only the selected facade, but its reached modules still own
    /// distinct source and nominal identities. Use Stage 0's retained module-root inventory.
    pub(crate) fn with_synthetic_sources(
        mut self,
        sources: &SourceDatabase,
        root: &std::path::Path,
        module_roots: &ModuleRootTable,
    ) -> Result<Self, InfrastructureFailure> {
        for ((slot, origin), owned) in sources
            .iter()
            .zip(&mut self.origins)
            .zip(&mut self.owned_sources)
        {
            let (Some(path), Some(origin)) = (&slot.canonical_os_path, origin) else {
                continue;
            };
            let Ok(mut relative_source_path) = path.strip_prefix(root) else {
                continue;
            };
            let module_root = module_roots.module_root_for_file(path);
            if module_root.as_deref() == Some(root) {
                // A standalone facade exports its own constants and can also re-export
                // same-directory helpers. Only the facade owns its selected root role.
                if matches!(
                    origin.role(),
                    ModuleRootRole::Normal | ModuleRootRole::Support
                ) && module_roots.root_role_for_file(path).is_none()
                {
                    *origin = origin.with_role(ModuleRootRole::Shared);
                }
            } else if let Some(module_root) = module_root.as_deref()
                && let Ok(logical_module_path) = module_root.strip_prefix(root)
            {
                let role = [ModuleRootRole::Normal, ModuleRootRole::Support]
                    .into_iter()
                    .find(|&role| {
                        module_roots.root_file_for_directory_surface(module_root, role)
                            == Some(path.as_ref())
                    })
                    .unwrap_or(ModuleRootRole::Shared);
                *origin = StableModuleOriginIdentity::from_relative_logical_path(
                    origin.package().clone(),
                    logical_module_path,
                    role,
                )?;
                // The inventory finds a module by walking the source file's ancestor directories.
                relative_source_path = path.strip_prefix(module_root).expect("module ancestor");
            }
            *owned = Some(StableOwnedSourceIdentity::from_relative_source_path(
                origin.clone(),
                relative_source_path,
            )?);
        }
        Ok(self)
    }

    /// Resolve the owning stable module origin for one physical source identity.
    ///
    /// The compilation root has no module origin. Asking for it is an internal invariant
    /// violation, as is resolving an identity outside the physical source table.
    pub(crate) fn origin_for(
        &self,
        source_id: SourceId,
    ) -> Result<Option<&StableModuleOriginIdentity>, InfrastructureFailure> {
        let physical_index = source_id.physical_index().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::DependencyResolution,
                "source module origin table: compilation-root SourceId has no module origin",
            )
        })?;

        match self.origins.get(physical_index) {
            Some(origin) => Ok(origin.as_ref()),
            None => Err(InfrastructureFailure::internal(
                CompilerStage::DependencyResolution,
                format!(
                    "source module origin table: out-of-range {source_id:?} at physical index {physical_index} (table has {} entries)",
                    self.origins.len()
                ),
            )),
        }
    }

    /// The number of physical source entries in the table.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.origins.len()
    }
}

#[cfg(test)]
#[path = "tests/source_module_origin_tests.rs"]
mod tests;
