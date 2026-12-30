//! Provider-backed import resolution for Stage 0 discovery.
//!
//! WHAT: `resolve_provider_backed_import` resolves a provider-backed import prefix to a canonical
//!       filesystem path, checks the build cache, calls the provider if needed, and records the
//!       result in the resolution table and package registry.
//! WHY:  directory projects resolve provider-owned targets through the boundary-aware namespace
//!       shared with compiler-semantic dependencies. Single-file synthetic compilation keeps its
//!       separate filesystem-backed resolver. Both lanes finish before the mutable fork
//!       is moved into the provider context.
use super::super::file_reference_resolution::SyntheticProviderTarget;
use super::*;
use crate::builder_surface::external_import_providers::provider::ResolvedExternalImport;
use crate::builder_surface::external_import_providers::provider_sources::ProviderSourceRegistrar;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceOwner;
use crate::builder_surface::package_metadata::PackageSetMembership;
use crate::compiler_frontend::compiler_messages::InvalidImportPathReason;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{imports, project_config};
use crate::compiler_frontend::paths::path_normalization::join_and_normalize_components;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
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
        binding_scope: match source_owner {
            ExternalImportSourceOwner::RegisteredPackage(package)
                if provider.package_scoped_bindings() =>
            {
                Some(package.clone())
            }
            _ => None,
        },
    };

    let mut resolved = if let Some(cached) = external_imports.cache.get_mut(&cache_key) {
        // Shipped membership upgrades the shared preparation for later hits.
        merge_runtime_asset_membership(cached, package_set_membership);
        cached.clone()
    } else {
        let provider_request = ExternalImportRequest {
            import_path: path_fork.render_portable(import_path, string_table, &mut Vec::new()),
            logical_source_path: cache_key.logical_source_path.clone(),
            binding_scope: cache_key.binding_scope.clone(),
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
        // Retain the provider's returned span builders before capturing any diagnosis.
        provider_sources.finish();
        let Some(mut resolved) = result.map_err(SourceDiscoveryError::Premerge)? else {
            return Ok(());
        };
        merge_runtime_asset_membership(&mut resolved, package_set_membership);
        external_imports.cache.insert(cache_key, resolved.clone());
        resolved
    };

    // Only the consumer's resolution carries its authored site. Synthetic discovery will
    // remap that site after the reachable source set receives its final IDs.
    if let Some(asset) = &mut resolved.runtime_asset {
        asset.source_span = source_span;
        asset.source_domain = match source_owner {
            ExternalImportSourceOwner::MainProject => None,
            ExternalImportSourceOwner::RegisteredPackage(package) => {
                Some(std::sync::Arc::new(package.clone()))
            }
        };
    }
    external_imports.resolution_table.insert(
        source_owner,
        consumer_canonical_path,
        raw_prefix,
        resolved,
    );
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

/// Resolve a provider target using the bounded ownership probes of the synthetic source walk.
pub(super) fn resolve_provider_target_via_filesystem(
    request: &ProviderBackedImportRequest<'_>,
    file_reference_resolver: &mut SingleFileReferenceResolver<'_>,
    string_table: &StringTable,
) -> Result<PathBuf, SourceDiscoveryError> {
    let resolver = request.project_path_resolver;
    let import_path = request.import_path;
    let span = request.source_span;
    let mut scratch = Vec::new();
    let components = request
        .path_fork
        .resolve_components(request.prefix_path, &mut scratch);

    // An explicit registered package prefix never grants access to physical files, even if
    // its backing tree is under the project or an ordinary module path shares its spelling.
    if resolver
        .source_package_root_for_dependency(components, string_table)
        .is_some()
    {
        return Err(imports::cross_module_import_not_exported(import_path, span).into());
    }

    // The consumer's canonical ancestry has already been probed when the walk reached it.
    // Ordinary standalone selections have no prepared module root table.
    let entry_root = resolver.entry_root();
    let declaring_file = request.consumer_canonical_path;
    let indexed_root;
    let module_root = if let Some(root) = file_reference_resolver
        .boundaries
        .probed_module_directory(declaring_file, entry_root)
    {
        root
    } else {
        indexed_root = resolver.module_root_for_file(declaring_file);
        indexed_root.as_deref().unwrap_or(entry_root)
    };
    let candidate = join_and_normalize_components(module_root, components, string_table);
    let spelled = components.iter().map(|name| string_table.resolve(*name));

    match file_reference_resolver.resolve_provider_target(
        resolver,
        module_root,
        declaring_file,
        &candidate,
        spelled,
    )? {
        SyntheticProviderTarget::Owned(canonical) => Ok(canonical),
        SyntheticProviderTarget::OutsideOwner => {
            Err(imports::cross_module_import_not_exported(import_path, span).into())
        }
        SyntheticProviderTarget::Missing => {
            Err(imports::missing_import_target(request.prefix_path, span).into())
        }
        SyntheticProviderTarget::EscapingLink => Err(imports::invalid_import_path(
            request.prefix_path,
            InvalidImportPathReason::EscapesProjectRoot,
            span,
        )
        .into()),
    }
}

/// Merge incoming boundary membership into one resolved runtime asset.
///
/// Shipped membership is positive and order-independent: a provider result cached under an
/// ordinary boundary may be reached again from a shipped package boundary, and the reverse must
/// not erase the installed-set fact.
fn merge_runtime_asset_membership(
    resolved: &mut ResolvedExternalImport,
    package_set_membership: PackageSetMembership,
) {
    if let Some(asset) = &mut resolved.runtime_asset {
        asset.package_set_membership = asset.package_set_membership.merge(package_set_membership);
    }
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
