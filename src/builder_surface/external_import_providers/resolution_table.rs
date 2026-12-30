//! Build-owned external import resolution table.
//!
//! Binding and runtime availability use the admitted consumer path within its compilation
//! boundary. Canonical package metadata also serves demand from calls through public interfaces.

use super::provider::ResolvedExternalImport;
use crate::compiler_frontend::external_packages::ExternalPackageId;
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::source::{SourceDatabase, SourceId};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A registered package and the project can admit the same physical source independently.
#[derive(Clone, Copy, Default)]
pub(crate) enum ExternalImportSourceOwner<'a> {
    #[default]
    MainProject,
    RegisteredPackage(&'a StablePackageIdentity),
}

type ExternalImportsBySource = HashMap<PathBuf, HashMap<String, ExternalPackageId>>;

#[derive(Clone, Debug, Default)]
pub struct ExternalImportResolutionTable {
    project_sources: ExternalImportsBySource,
    package_sources: HashMap<StablePackageIdentity, ExternalImportsBySource>,
    resolved_by_package_id: HashMap<ExternalPackageId, ResolvedExternalImport>,
}

impl ExternalImportResolutionTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records availability for one admitted consumer and its checked import prefix.
    pub(crate) fn insert(
        &mut self,
        owner: ExternalImportSourceOwner<'_>,
        canonical_source: &Path,
        import_prefix: &str,
        result: ResolvedExternalImport,
    ) {
        let sources = match owner {
            ExternalImportSourceOwner::MainProject => &mut self.project_sources,
            ExternalImportSourceOwner::RegisteredPackage(package) => {
                self.package_sources.entry(package.clone()).or_default()
            }
        };
        let package_id = result.package_id;
        sources
            .entry(canonical_source.to_path_buf())
            .or_default()
            .insert(import_prefix.to_owned(), package_id);
        self.resolved_by_package_id.insert(package_id, result);
    }

    /// A synthetic project's import spans were minted before its final source order.
    /// Registered packages have independent source domains and must not be renumbered.
    pub(crate) fn project_asset_spans_mut(
        &mut self,
    ) -> impl Iterator<Item = &mut crate::compiler_frontend::source::SourceSpan> {
        self.resolved_by_package_id
            .values_mut()
            .filter_map(|resolved| resolved.runtime_asset.as_mut())
            .filter(|asset| asset.source_domain.is_none())
            .filter_map(|asset| asset.source_span.as_mut())
    }

    /// Borrow canonical runtime metadata for a package reached through executable demand.
    pub(crate) fn get_by_package_id(
        &self,
        package_id: ExternalPackageId,
    ) -> Option<&ResolvedExternalImport> {
        self.resolved_by_package_id.get(&package_id)
    }

    pub(crate) fn for_owner(
        &self,
        owner: ExternalImportSourceOwner<'_>,
    ) -> ExternalImportSourceResolutions<'_> {
        let sources = match owner {
            ExternalImportSourceOwner::MainProject => Some(&self.project_sources),
            ExternalImportSourceOwner::RegisteredPackage(package) => {
                self.package_sources.get(package)
            }
        };
        ExternalImportSourceResolutions {
            scope: sources.map(|sources| ExternalImportSourceScope {
                sources,
                resolved_by_package_id: &self.resolved_by_package_id,
            }),
        }
    }
}

/// A boundary's availability view. Direct compiler services with no Stage 0 provider work use
/// the empty view.
#[derive(Clone, Copy, Default)]
pub(crate) struct ExternalImportSourceResolutions<'a> {
    scope: Option<ExternalImportSourceScope<'a>>,
}

#[derive(Clone, Copy)]
struct ExternalImportSourceScope<'a> {
    sources: &'a ExternalImportsBySource,
    resolved_by_package_id: &'a HashMap<ExternalPackageId, ResolvedExternalImport>,
}

impl<'a> ExternalImportSourceResolutions<'a> {
    /// The binding phase receives final source IDs, which may differ from traversal IDs.
    pub(crate) fn get_for_source(
        self,
        source_files: &SourceDatabase,
        source: SourceId,
        import_prefix: &str,
    ) -> Option<&'a ResolvedExternalImport> {
        let source = source_files.get(source)?.canonical_os_path.as_deref()?;
        self.get(source, import_prefix)
    }

    pub(crate) fn get(
        self,
        canonical_source: &Path,
        import_prefix: &str,
    ) -> Option<&'a ResolvedExternalImport> {
        let scope = self.scope?;
        let package_id = scope.sources.get(canonical_source)?.get(import_prefix)?;
        scope.resolved_by_package_id.get(package_id)
    }

    /// Returns source-owned availability. Candidate projection deduplicates the package IDs and
    /// defines publication order.
    pub(crate) fn package_ids_for_paths<'paths>(
        self,
        canonical_sources: &'paths [&'paths Path],
    ) -> impl Iterator<Item = ExternalPackageId> + 'paths
    where
        'a: 'paths,
    {
        canonical_sources
            .iter()
            .filter_map(move |source| self.scope?.sources.get(*source))
            .flat_map(|prefixes| prefixes.values().copied())
    }
}
