//! Source-backed package discovery and boundary indexing for Stage 0.
//!
//! WHAT: indexes independently registered source-backed package roots and builds one independent
//! `SourceTreeIndex` per selected package boundary.
//! WHY: source-backed package discovery and filesystem indexing belong to Stage 0. Keeping their
//! one traversal here prevents path resolution and frontend semantics from rediscovering package
//! roots, public surfaces or sibling collisions. Canonical project-local packages are structural
//! support roots owned by `SourceTreeIndex`; this module does not interpret legacy config folders.

use crate::builder_surface::definition::damaged_package_set_report;
use crate::builder_surface::external_import_providers::registry::ExternalImportProviderRegistry;
use crate::builder_surface::{
    PackageOrigin, ProvidedSourceRoot, SourceFileKindRegistry, SourcePackageRegistry,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::{InvalidConfigReason, PreparedFailure};
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::source_packages::root_file::PreparedSourcePackageRoots;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::projects::settings::Config;

use super::project_structure_diagnostics::capture_structure_diagnostic;
use super::source_tree_index::SourceTreeIndex;

use std::fs;

/// One source-package boundary index paired with its package prefix, in deterministic order.
///
/// WHAT: owned by [`SourcePackageBoundaryIndexes`] and iterated in package-prefix order so the
/// Stage 0 package-boundary owner preserves one canonical package order at every surface.
#[derive(Debug)]
pub(crate) struct SourcePackageBoundaryIndex {
    package_prefix: String,
    index: SourceTreeIndex,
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
        self.indexes
            .binary_search_by(|entry| entry.package_prefix.as_str().cmp(package_prefix))
            .ok()
            .map(|index| &self.indexes[index].index)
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
        let mut entries = Vec::with_capacity(self.indexes.len());

        for (package_prefix, index) in self.iter() {
            let root = index.entry_root().to_path_buf();
            let root_file = index
                .package_public_root_file()
                .expect("a successful package boundary index has a support facade root")
                .to_path_buf();
            entries.push((package_prefix.to_owned(), root, root_file));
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
        let diagnostic = config.config_diagnostic("name", reason, &mut diagnostic_strings);
        return Err(capture_structure_diagnostic(diagnostic, string_table));
    }
    Ok(())
}

/// Build one source-package boundary index per registered source-backed package.
///
/// WHAT: canonicalizes each registered filesystem root, traverses it as an independent
/// `SourceTreeIndex` with its own stable package identity, and stores the indexes in
/// deterministic package-prefix order. The traversal owns direct root discovery and sibling
/// `.moth` file/folder collisions for each package tree, so no separate package-root or
/// package-tree collision scan remains.
/// WHY: Stage 0 owns filesystem preparation. Each package boundary owns a separate index so
/// raw `SourceId`/`ModuleId` values never cross boundaries, and the resolver view is derived
/// from indexed facts rather than rediscovered.
pub(crate) fn build_source_package_boundary_indexes(
    source_packages: &SourcePackageRegistry,
    source_file_kinds: &SourceFileKindRegistry,
    external_import_providers: &ExternalImportProviderRegistry,
    string_table: &mut StringTable,
) -> Result<SourcePackageBoundaryIndexes, PreparedFailure> {
    let mut indexes = Vec::new();

    for package in source_packages.iter() {
        let ProvidedSourceRoot::Filesystem(path) = &package.root;
        // Canonicalize each registered filesystem root before traversal so the package index
        // never proceeds against a path whose canonicalization failed.
        let canonical_root = fs::canonicalize(path).map_err(|error| {
            let mut reason = format!("Failed to canonicalize source-backed package root: {error}");
            if let Some(report) = damaged_package_set_report(package.package_set_membership) {
                reason.push_str(". ");
                reason.push_str(&report);
            }
            InfrastructureFailure::filesystem(
                crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                path,
                reason,
            )
        })?;

        let package_identity =
            StablePackageIdentity::source_package(package.metadata.origin, &package.package_prefix);

        let index = SourceTreeIndex::discover_package(
            canonical_root,
            package_identity,
            &package.package_prefix,
            package.package_set_membership,
            source_file_kinds,
            external_import_providers,
            string_table,
        )?;

        indexes.push(SourcePackageBoundaryIndex {
            package_prefix: package.package_prefix.clone(),
            index,
        });
    }

    // `source_packages.iter()` already yields package-prefix order from the registry's `BTreeMap`,
    // so the owner preserves one canonical package order without an explicit re-sort.
    Ok(SourcePackageBoundaryIndexes { indexes })
}
