//! Provider-backed import resolution for Stage 0 discovery.
//!
//! WHAT: `resolve_provider_backed_import` resolves a provider-backed import prefix to a canonical
//!       filesystem path, checks the build cache, calls the provider if needed, and records the
//!       result in the resolution table and package registry.
//! WHY:  directory projects resolve provider-owned targets through the boundary-aware namespace
//!       shared with compiler-semantic dependencies. Single-file synthetic compilation keeps its
//!       separate filesystem-backed resolver. Both lanes finish before the mutable fork
//!       is moved into the provider context.
use super::super::file_reference_resolution::SyntheticBoundaries;
use super::*;
use crate::builder_surface::external_import_providers::provider::ResolvedExternalImport;
use crate::builder_surface::external_import_providers::provider_sources::ProviderSourceRegistrar;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceOwner;
use crate::builder_surface::package_metadata::PackageSetMembership;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{imports, project_config};
use crate::compiler_frontend::paths::compile_time_paths::CompileTimePathBase;
use crate::compiler_frontend::paths::dependency_resolution::{
    DependencyPathBase, validate_dependency_boundary,
};
use crate::compiler_frontend::paths::path_normalization::join_and_normalize_components;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
// -------------------------
//  Provider-backed import resolution
// -------------------------

pub(super) struct ProviderBackedImportRequest<'a> {
    pub(super) consumer_canonical_path: &'a Path,
    pub(super) source_owner: ExternalImportSourceOwner<'a>,
    pub(super) import_path: PathId,
    pub(super) source_span: Option<SourceSpan>,
    pub(super) prefix_path: PathId,
    pub(super) raw_prefix: &'a str,
    pub(super) provider: &'a std::sync::Arc<dyn ExternalImportProvider>,
    pub(super) project_path_resolver: &'a ProjectPathResolver,
    /// Registration provenance of the boundary that owns this provider source.
    ///
    /// Synthetic traversal has no directory index and supplies `Ordinary`. Package boundaries
    /// compile through their directory resolution and supply their registered membership.
    pub(super) package_set_membership: PackageSetMembership,
    /// The caller-owned discovery fork the provider must intern into.
    pub(super) path_fork: &'a mut PathInternerFork,
    /// Boundary-owned registration for provider files whose diagnostics need exact spans.
    pub(super) provider_sources: &'a mut dyn ProviderSourceRegistrar,
}

/// Admit a boundary-checked provider target, reusing the build cache before invoking the provider.
pub(super) fn resolve_provider_backed_import(
    request: ProviderBackedImportRequest<'_>,
    canonical_source_path: PathBuf,
    external_imports: &mut ExternalImportDiscoveryState<'_>,
    string_table: &mut StringTable,
) -> Result<(), SourceDiscoveryError> {
    let ProviderBackedImportRequest {
        consumer_canonical_path,
        source_owner,
        import_path,
        source_span,
        prefix_path: _,
        raw_prefix,
        provider,
        project_path_resolver,
        package_set_membership,
        path_fork,
        provider_sources,
    } = request;

    let logical_source_path =
        provider_logical_source_path(source_owner, project_path_resolver, &canonical_source_path)
            .map_err(SourceDiscoveryError::from)?;
    let cache_key = ExternalImportCacheKey {
        canonical_source_path,
        logical_source_path,
        provider_kind: provider.kind(),
    };

    // Boundaries may share a provider result only when they give the file the same logical
    // identity. An incoming shipped membership can then upgrade that result for later hits.
    let cached = match external_imports.cache.get_mut(&cache_key) {
        Some(cached) => {
            merge_runtime_asset_membership(cached, package_set_membership);
            Some(cached.clone())
        }
        None => None,
    };
    if let Some(cached) = cached {
        external_imports.resolution_table.insert(
            source_owner,
            consumer_canonical_path,
            raw_prefix,
            cached,
        );
        return Ok(());
    }

    let provider_request = ExternalImportRequest {
        import_path: path_fork.render_portable(import_path, string_table, &mut Vec::new()),
        logical_source_path: cache_key.logical_source_path.clone(),
        canonical_source_path: cache_key.canonical_source_path.clone(),
        source_span,
    };

    let result = {
        let mut context = ExternalImportProviderContext {
            package_registry: external_imports.external_packages,
            cache: external_imports.cache,
            path_fork,
            string_table,
            provider_sources: Some(&mut *provider_sources),
        };

        provider.resolve_external_import(provider_request, &mut context)
    };
    // The provider has returned every span builder it borrowed, even when it reported a source
    // diagnostic, so the boundary can retain them ahead of diagnostic capture.
    provider_sources.finish();
    let result = result.map_err(SourceDiscoveryError::Premerge)?;

    if let Some(mut resolved) = result {
        // Providers own parsing and symbol registration, not package-set provenance. The
        // boundary that admitted this source supplies it here.
        merge_runtime_asset_membership(&mut resolved, package_set_membership);
        external_imports.cache.insert(cache_key, resolved.clone());

        external_imports.resolution_table.insert(
            source_owner,
            consumer_canonical_path,
            raw_prefix,
            resolved,
        );
    }

    Ok(())
}

pub(super) fn provider_logical_source_path(
    owner: ExternalImportSourceOwner<'_>,
    resolver: &ProjectPathResolver,
    canonical_source: &Path,
) -> Result<PortableResourcePath, InfrastructureFailure> {
    let logical_source = resolver.logical_path_for_canonical_file(canonical_source)?;
    let logical_source = match owner {
        ExternalImportSourceOwner::RegisteredPackage(package)
            if package.exact_build().is_some() =>
        {
            // Bindings and emitted assets both use this path. The indexed source tree cannot
            // admit a real `_moth-packages` directory, and relocation cannot change the mount.
            let mut namespaced = Path::new("_moth-packages").join(package.portable_mount_path());
            namespaced.push(logical_source);
            namespaced
        }
        _ => logical_source,
    };
    PortableResourcePath::from_relative_logical_path(&logical_source)
}

/// Resolve a single-file provider import target through the filesystem.
///
/// WHAT: the single-file synthetic-module mode retains its filesystem-backed provider
/// resolution, canonicalizing the normalized candidate and checking the module boundary from
/// the resolver's root tables. This is deliberately separate from the directory index path.
pub(super) fn resolve_provider_target_via_filesystem(
    request: &ProviderBackedImportRequest<'_>,
    boundaries: &mut SyntheticBoundaries,
    string_table: &StringTable,
) -> Result<PathBuf, SourceDiscoveryError> {
    let canonical_source_path =
        resolve_provider_prefix_to_canonical_path(request, boundaries, string_table)?;

    // Enforce module/package boundaries for provider-backed imports.
    check_provider_dependency_module_boundary(
        request.consumer_canonical_path,
        &canonical_source_path,
        request.import_path,
        request.source_span,
        request.project_path_resolver,
    )?;

    Ok(canonical_source_path)
}

/// Merge incoming boundary membership into one resolved runtime asset.
///
/// Shipped membership is positive and order-independent: a provider result cached under an
/// ordinary boundary may be reached again from a shipped package boundary, and the reverse must
/// not erase the installed-set fact. Returns whether the asset changed.
fn merge_runtime_asset_membership(
    resolved: &mut ResolvedExternalImport,
    package_set_membership: PackageSetMembership,
) -> bool {
    let Some(runtime_asset) = resolved.runtime_asset.as_mut() else {
        return false;
    };
    let merged = runtime_asset
        .package_set_membership
        .merge(package_set_membership);
    if merged == runtime_asset.package_set_membership {
        return false;
    }
    runtime_asset.package_set_membership = merged;
    true
}

/// Resolves a provider import prefix to a canonical filesystem path without selecting a compiler
/// source extension candidate.
///
/// WHAT: reuses the normal base/boundary/case rules from `ProjectPathResolver` but skips the
/// extension candidate selection used by isolated compiler-source resolution.
fn resolve_provider_prefix_to_canonical_path(
    request: &ProviderBackedImportRequest<'_>,
    boundaries: &mut SyntheticBoundaries,
    string_table: &StringTable,
) -> Result<PathBuf, SourceDiscoveryError> {
    let prefix_path = request.prefix_path;
    let source_span = request.source_span;
    let path_fork = &*request.path_fork;
    let declaring_file = request.consumer_canonical_path;
    let project_path_resolver = request.project_path_resolver;
    let mut components = Vec::new();
    let components = path_fork.resolve_components(prefix_path, &mut components);
    let base =
        match project_path_resolver.source_package_root_for_dependency(components, string_table) {
            Some(package_base) => package_base,
            None => {
                // Dependency paths are module-root-relative. Synthetic traversal has no indexed
                // module namespace, so it derives the same owning boundary from the resolver's
                // retained module roots and uses the entry root only for the default module.
                let module_root = project_path_resolver
                    .module_root_for_file(declaring_file)
                    .unwrap_or_else(|| project_path_resolver.entry_root().to_path_buf());
                DependencyPathBase {
                    kind: CompileTimePathBase::EntryRoot,
                    root: module_root,
                    matched_components: 0,
                }
            }
        };

    // A package root already represents its complete registered prefix.
    let normalized = join_and_normalize_components(
        &base.root,
        &components[base.matched_components..],
        string_table,
    );

    let root = project_path_resolver.entry_root();
    if boundaries.is_raw_source(&normalized, root)? {
        return Err(
            imports::cross_module_import_not_exported(request.import_path, source_span).into(),
        );
    }
    let canonical = fs::canonicalize(&normalized).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            SourceDiscoveryError::from(imports::missing_import_target(prefix_path, source_span))
        } else {
            SourceDiscoveryError::from(InfrastructureFailure::filesystem(
                crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                declaring_file,
                format!(
                    "Failed to canonicalize external import prefix '{}': {error}",
                    portable_path_text(&normalized)
                ),
            ))
        }
    })?;

    validate_dependency_boundary(&canonical, &base, prefix_path, path_fork)
        .map_err(SourceDiscoveryError::from)?;
    if boundaries.is_raw_source(&canonical, root)? {
        return Err(
            imports::cross_module_import_not_exported(request.import_path, source_span).into(),
        );
    }

    Ok(canonical)
}

// -------------------------
//  Provider import boundary check
// -------------------------

/// Enforce that a provider-backed dependency does not cross a module or source-backed package boundary.
///
/// WHAT: .js files are private implementation details of the module or package that owns them.
///       Cross-module or cross-package .js dependencies bypass the public surface and are rejected.
/// WHY: provider-backed dependencies must obey the same visibility boundaries as .moth source dependencies.
fn check_provider_dependency_module_boundary(
    declaring_file: &Path,
    target_file: &Path,
    dependency_path: PathId,
    source_span: Option<SourceSpan>,
    project_path_resolver: &ProjectPathResolver,
) -> Result<(), SourceDiscoveryError> {
    let consumer_container = provider_dependency_container(project_path_resolver, declaring_file);
    let target_container = provider_dependency_container(project_path_resolver, target_file);

    if consumer_container != target_container {
        return Err(SourceDiscoveryError::from(
            imports::cross_module_import_not_exported(dependency_path, source_span),
        ));
    }

    Ok(())
}

/// Determine the boundary "container" of a file for provider import checks.
///
/// WHAT: returns the module root, source-backed package root, or entry root that contains the file.
/// WHY: two files in the same container may freely import each other's .js files.
fn provider_dependency_container(
    project_path_resolver: &ProjectPathResolver,
    file: &Path,
) -> Option<PathBuf> {
    // Module roots are the most specific boundaries.
    if let Some(root) = project_path_resolver.module_root_for_file(file) {
        return Some(root);
    }

    // Source-backed packages are the next boundary. Use the resolver's nearest-root policy so nested
    // packages do not inherit provider access from an outer registered root.
    if let Some((_, root)) = project_path_resolver.source_package_for_file(file) {
        return Some(root.to_path_buf());
    }

    // Everything under the entry root belongs to the default module.
    if file.starts_with(project_path_resolver.entry_root()) {
        return Some(project_path_resolver.entry_root().to_path_buf());
    }

    None
}

// -------------------------
//  Diagnostic Helpers
// -------------------------

pub(super) fn unsupported_builder_package_error(
    package_path: &str,
    source_span: Option<SourceSpan>,
    strings: &mut DiagnosticStringBuilder<'_>,
) -> DiagnosticDraft {
    let package_path_id = strings.intern(package_path);
    project_config::unsupported_builder_package(package_path_id, source_span)
}

pub(super) fn unsupported_external_extension_error(
    import_path: PathId,
    extension: &str,
    source_span: Option<SourceSpan>,
    strings: &mut DiagnosticStringBuilder<'_>,
) -> DiagnosticDraft {
    let extension_id = strings.intern(extension);
    imports::unsupported_external_extension(import_path, extension_id, source_span)
}
