//! Source-backed package discovery and boundary indexing for Stage 0.
//!
//! WHAT: indexes independently registered source-backed package roots and builds one independent
//! `SourceTreeIndex` per selected package boundary.
//! WHY: source-backed package discovery and filesystem indexing belong to Stage 0. Keeping their
//! one traversal here prevents path resolution and frontend semantics from rediscovering package
//! roots, public surfaces or sibling collisions. Canonical project-local packages are structural
//! support roots owned by `SourceTreeIndex`; this module does not interpret legacy config folders.

use crate::build_system::package_selection::{
    PackageRootBindings, SelectedSourcePackage, SelectedSourcePackages,
};
use crate::builder_surface::definition::damaged_package_set_report;
use crate::builder_surface::external_import_providers::registry::ExternalImportProviderRegistry;
use crate::builder_surface::package_metadata::PackageSetMembership;
use crate::builder_surface::{
    PackageOrigin, ProvidedSourceRoot, SourceFileKindRegistry, SourcePackageRegistry,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, InvalidConfigReason, PreparedFailure,
};
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::source::SourceDatabaseBuilder;
use crate::compiler_frontend::source_packages::root_file::PreparedSourcePackageRoots;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::projects::settings::Config;

use super::project_structure_diagnostics::capture_structure_diagnostic;
use super::source_tree_index::{ProjectConfigSource, SourceTreeIndex};

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::{fmt, fs};

/// One source-package boundary index paired with its package prefix, in deterministic order.
///
/// WHAT: owned by [`SourcePackageBoundaryIndexes`] and iterated in package-prefix order so the
/// Stage 0 package-boundary owner preserves one canonical package order at every surface.
pub(crate) struct SourcePackageBoundaryIndex {
    package_prefix: String,
    index: SourceTreeIndex,
    bindings: Option<PackageRootBindings>,
    config_owner: Option<(Config, SourceDatabaseBuilder)>,
}

impl fmt::Debug for SourcePackageBoundaryIndex {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SourcePackageBoundaryIndex")
            .field("package_prefix", &self.package_prefix)
            .field("index", &self.index)
            .field("bindings", &self.bindings)
            .finish_non_exhaustive()
    }
}

/// The Stage 0 owner of one independent [`SourceTreeIndex`] per selected source-package boundary.
///
/// WHAT: stores one boundary index per registered source-backed package in deterministic
/// package-prefix order. Each index holds a stable package identity, module and source
/// descriptors, and ownership tables addressed by local `ModuleId` and `SourceRecordIndex`.
/// The boundary's `SourceDatabase` assigns `SourceId`s when it registers those source rows.
/// WHY: the build-system authority requires Core, Builder and dependency source packages to
/// compile as separate graphs with their own source indexes. This owner is the single Stage 0
/// home for those indexes, and the resolver's narrow package-root view is derived from it
/// without another filesystem scan.
#[derive(Debug, Default)]
pub(crate) struct SourcePackageBoundaryIndexes {
    indexes: Vec<SourcePackageBoundaryIndex>,
    project_bindings: PackageRootBindings,
}

impl SourcePackageBoundaryIndexes {
    /// Iterate the boundary indexes in deterministic package-prefix order.
    ///
    /// Production code derives the resolver view from this iteration; focused tests inspect the
    /// boundary-local indexes through the same single surface.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &SourceTreeIndex)> {
        self.indexes
            .iter()
            .map(|entry| (entry.package_prefix.as_str(), &entry.index))
    }

    /// Look up one registered package boundary by its exact `@`-stripped prefix.
    ///
    /// WHY: route prepublication addresses a boundary by its registered prefix and the vector is
    ///      already sorted, so binary search keeps that lookup logarithmic. External dependency
    ///      routing deliberately walks every boundary instead: it must test route suffixes and
    ///      private-path rejection against the full registration set, not one known prefix.
    pub(crate) fn get(&self, package_prefix: &str) -> Option<&SourceTreeIndex> {
        Some(&self.indexes[self.position(package_prefix)?].index)
    }

    fn position(&self, package_prefix: &str) -> Option<usize> {
        self.indexes
            .binary_search_by(|entry| entry.package_prefix.as_str().cmp(package_prefix))
            .ok()
    }

    pub(super) fn shared_prefixes(&self) -> impl Iterator<Item = &str> {
        self.indexes
            .iter()
            .filter(|entry| entry.bindings.is_none())
            .map(|entry| entry.package_prefix.as_str())
    }

    pub(super) fn is_exact_package(&self, boundary_key: &str) -> bool {
        self.position(boundary_key)
            .is_some_and(|index| self.indexes[index].bindings.is_some())
    }

    pub(super) fn package_bindings(&self, consumer: Option<&str>) -> Option<&PackageRootBindings> {
        match consumer {
            None => Some(&self.project_bindings),
            Some(key) => self.indexes[self.position(key)?].bindings.as_ref(),
        }
    }

    pub(super) fn take_package_config(
        &mut self,
        boundary_key: &str,
    ) -> Option<(Config, SourceDatabaseBuilder)> {
        let index = self.position(boundary_key)?;
        self.indexes[index].config_owner.take()
    }

    pub(super) fn attach_selected_packages(
        &mut self,
        catalogue: SelectedSourcePackages,
        source_file_kinds: &SourceFileKindRegistry,
        external_import_providers: &ExternalImportProviderRegistry,
        strings: &mut StringTable,
    ) -> Result<(), PreparedFailure> {
        self.project_bindings = catalogue.project_bindings;
        if catalogue.packages.is_empty() {
            return Ok(());
        }
        // These indexes are admitted once, in canonical order rather than library search order.
        for (package_prefix, package) in catalogue.packages {
            let SelectedSourcePackage {
                identity,
                root,
                config,
                sources,
                bindings,
            } = package;
            let config_source = sources
                .config_source_id()
                .map(|source_id| ProjectConfigSource {
                    source_id,
                    source_files: sources.sources().as_ref(),
                });
            let index = SourceTreeIndex::discover_package(
                root,
                identity,
                &package_prefix,
                PackageSetMembership::Ordinary,
                config_source,
                source_file_kinds,
                external_import_providers,
                strings,
            )?;
            self.indexes.push(SourcePackageBoundaryIndex {
                package_prefix,
                index,
                bindings: Some(bindings),
                config_owner: Some((config, sources)),
            });
        }
        self.indexes
            .sort_unstable_by(|left, right| left.package_prefix.cmp(&right.package_prefix));
        if self
            .indexes
            .windows(2)
            .any(|pair| pair[0].package_prefix == pair[1].package_prefix)
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ProjectBuildAssembly,
                "selected exact package key overlaps a shared registration",
            )
            .into());
        }
        Ok(())
    }

    /// Derive the resolver's narrow package-root view from indexed facts.
    ///
    /// WHAT: projects each boundary index to its canonical root directory and selected
    /// `@package.moth` support facade, producing the immutable [`PreparedSourcePackageRoots`]
    /// contract that path resolution consumes. No `read_dir`, canonicalize or root-file
    /// discovery pass runs here; missing and multiple roots were already rejected as structured
    /// diagnostics during index construction, so every successful index contributes one validated
    /// support facade. A paired package's normal root never becomes the external surface.
    pub(crate) fn prepared_source_package_roots(&self) -> PreparedSourcePackageRoots {
        let mut entries = Vec::new();

        for entry in self.indexes.iter().filter(|entry| entry.bindings.is_none()) {
            let (package_prefix, index) = (&entry.package_prefix, &entry.index);
            let root = index.entry_root().to_path_buf();
            let root_file = index
                .package_public_root_file()
                .expect("a successful package boundary index has a support facade root")
                .to_path_buf();
            entries.push((package_prefix.clone(), root, root_file));
        }

        PreparedSourcePackageRoots::from_entries(entries)
    }
}

/// Reject a registered project-local package that reuses the project package name.
///
/// WHAT: compares every project-local source-backed package prefix with the configured project
///       package name before any package boundary is indexed.
/// WHY: [`StablePackageIdentity::project_local`] and [`StablePackageIdentity::source_package`]
///      both key a project-local identity by that one name. Reusing the name would make unrelated
///      module and declaration origins equal, so const and generic rows could collide even when
///      nothing imports or calls either package. The identity model itself deliberately stays
///      unchanged, so the ambiguous registration is rejected instead.
pub(crate) fn reject_project_package_prefix_collision(
    config: &Config,
    source_packages: &SourcePackageRegistry,
    string_table: &mut StringTable,
) -> Result<(), PreparedFailure> {
    for package in source_packages.iter() {
        if package.metadata.origin != PackageOrigin::ProjectLocal
            || package.package_prefix != config.project_name
        {
            continue;
        }
        let ProvidedSourceRoot::Filesystem(root) = &package.root;
        let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
        let reason = InvalidConfigReason::ProjectPackagePrefixCollision {
            project_name: diagnostic_strings.intern(&config.project_name),
            prefix: diagnostic_strings.intern(&package.package_prefix),
            package_root: diagnostic_strings.intern_path(root),
        };
        let diagnostic = config.config_diagnostic("project_name", reason, &mut diagnostic_strings);
        return Err(capture_structure_diagnostic(diagnostic, string_table));
    }
    Ok(())
}

pub(in crate::build_system) fn canonical_registered_source_root(
    root: &ProvidedSourceRoot,
    membership: PackageSetMembership,
) -> Result<PathBuf, InfrastructureFailure> {
    let ProvidedSourceRoot::Filesystem(path) = root;
    fs::canonicalize(path).map_err(|error| {
        let mut reason = format!("Failed to canonicalize source-backed package root: {error}");
        if let Some(report) = damaged_package_set_report(membership) {
            reason.push_str(". ");
            reason.push_str(&report);
        }
        InfrastructureFailure::filesystem(CompilerStage::ProjectBuildAssembly, path, reason)
    })
}

/// Build one source-package boundary index per registered source-backed package.
///
/// WHAT: uses canonical roots prepared for exact-package selection if present, otherwise prepares
/// them here, then traverses each root once in deterministic package-prefix order.
/// WHY: Stage 0 owns filesystem preparation. Each package boundary owns a separate index so
/// raw `SourceId`/`ModuleId` values never cross boundaries, and the resolver view is derived
/// from indexed facts rather than rediscovered.
pub(crate) fn build_source_package_boundary_indexes(
    source_packages: &SourcePackageRegistry,
    mut prepared_roots: Option<BTreeMap<String, PathBuf>>,
    source_file_kinds: &SourceFileKindRegistry,
    external_import_providers: &ExternalImportProviderRegistry,
    string_table: &mut StringTable,
) -> Result<SourcePackageBoundaryIndexes, PreparedFailure> {
    let mut indexes = Vec::new();

    for package in source_packages.iter() {
        let canonical_root = match &mut prepared_roots {
            Some(roots) => roots.remove(&package.package_prefix).unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "exact-package selection must prepare every registered source root"
                )
            }),
            None => {
                canonical_registered_source_root(&package.root, package.package_set_membership)?
            }
        };

        let package_identity =
            StablePackageIdentity::source_package(package.metadata.origin, &package.package_prefix);

        let index = SourceTreeIndex::discover_package(
            canonical_root,
            package_identity,
            &package.package_prefix,
            package.package_set_membership,
            None,
            source_file_kinds,
            external_import_providers,
            string_table,
        )?;

        indexes.push(SourcePackageBoundaryIndex {
            package_prefix: package.package_prefix.clone(),
            index,
            bindings: None,
            config_owner: None,
        });
    }

    // `source_packages.iter()` already yields package-prefix order from the registry's `BTreeMap`,
    // so the owner preserves one canonical package order without an explicit re-sort.
    Ok(SourcePackageBoundaryIndexes {
        indexes,
        project_bindings: PackageRootBindings::new(),
    })
}
