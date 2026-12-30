//! Build-owned cache for external import provider results.
//!
//! Reuses prepared provider work within one build when the physical file, logical source
//! identity, provider kind and any package binding scope agree.

use super::provider::{ExternalImportProviderKind, ResolvedExternalImport};
use crate::compiler_frontend::paths::resource_identity::PortableResourcePath;
use std::collections::HashMap;
use std::path::PathBuf;

/// A provider result depends on both the bytes it reads and the logical identity it registers.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExternalImportCacheKey {
    pub canonical_source_path: PathBuf,
    pub(crate) logical_source_path: PortableResourcePath,
    pub provider_kind: ExternalImportProviderKind,
    pub(crate) binding_scope:
        Option<crate::compiler_frontend::semantic_identity::StablePackageIdentity>,
}

/// Build-owned cache for external import resolution.
///
/// WHAT: maps cache keys to previously resolved imports within a single build.
/// WHY: provider parsing can be expensive; caching keeps compile times predictable.
#[derive(Clone, Debug, Default)]
pub struct ExternalImportProviderCache {
    entries: HashMap<ExternalImportCacheKey, ResolvedExternalImport>,
}

impl ExternalImportProviderCache {
    /// Creates an empty cache.
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    /// Returns a cached resolved import if one exists for the given key.
    pub fn get(&self, key: &ExternalImportCacheKey) -> Option<&ResolvedExternalImport> {
        self.entries.get(key)
    }

    /// Returns one cached resolved import for in-place provenance upgrade.
    pub(crate) fn get_mut(
        &mut self,
        key: &ExternalImportCacheKey,
    ) -> Option<&mut ResolvedExternalImport> {
        self.entries.get_mut(key)
    }

    /// Cache preparation facts, not the authored site of the consumer that first requested them.
    pub fn insert(&mut self, key: ExternalImportCacheKey, mut value: ResolvedExternalImport) {
        if let Some(asset) = &mut value.runtime_asset {
            asset.source_span = None;
            asset.source_domain = None;
        }
        self.entries.insert(key, value);
    }

    /// Returns true if the cache contains an entry for the given key.
    pub fn contains_key(&self, key: &ExternalImportCacheKey) -> bool {
        self.entries.contains_key(key)
    }
}
