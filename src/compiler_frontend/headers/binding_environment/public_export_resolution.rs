//! Header-stage public export boundary resolution.
//!
//! WHAT: resolves cross-package and cross-module-root dependencies through the target module's public
//! export maps.
//! WHY: source-backed package modules and regular module roots expose symbols only through their
//! prepared root files; external consumers cannot bypass those public surfaces.
//! MUST NOT: perform general dependency target resolution (that belongs in `target_resolution.rs`).

use crate::compiler_frontend::compiler_messages::ImportPublicSurfaceType;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{imports, token_lexical};
use crate::compiler_frontend::external_packages::ExternalSymbolId;
use crate::compiler_frontend::headers::binding_environment::diagnostics;
use crate::compiler_frontend::headers::binding_environment::target_resolution::suffix_matches_with_optional_source_extension;
use crate::compiler_frontend::headers::module_symbols::{
    ModuleRootBoundary, PublicExportEntry, PublicExportTarget,
};
use crate::compiler_frontend::semantic_identity::ModuleRootRole;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::source_packages::match_package_prefix;
use crate::compiler_frontend::symbols::identity::DependencySelectionId;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use rustc_hash::{FxHashMap, FxHashSet};

/// Result for public export boundary checks.
///
/// Public-export checks use the same compact `DiagnosticDraft` boundary as
/// their callers.
type BoundaryCheckResult<T> = Result<T, DiagnosticDraft>;

/// Result of looking up a dependency path against a module public export.
pub(crate) enum PublicExportLookupResult {
    /// File-based lookup must stay relative to the authoring module, even when
    /// multiple reached modules contain helpers with the same basename.
    NotAPublicExportBoundary(PathId),
    /// No route on the visible child matches the dependency clause. Unlike
    /// a missing selection, the error belongs to the whole authored path.
    UnpublishedRoute,
    /// The public export surface exports a source symbol with this canonical path.
    ExportedSource { path: PathId },
    /// The public surface exports one provider-backed selection. Its shell and selected provider
    /// name must be joined against the completed provider interface by the binding consumer.
    ExportedProviderSelection {
        selection: DependencySelectionId,
        local_path: PathId,
        source_name: StringId,
        diagnostic_path: PathId,
    },
    /// The public export surface exports an external package symbol.
    ExportedExternal { symbol_id: ExternalSymbolId },
    /// The dependency targets a public export surface but the requested symbol is not exported.
    NotExported {
        public_surface_name: String,
        public_surface_type: PublicExportSurfaceType,
    },
}

/// Classification of public export for diagnostic messages.
pub(crate) enum PublicExportSurfaceType {
    SourcePackage,
    ModuleRoot,
}

/// Input bundle for public export boundary resolution.
///
/// WHY: boundary resolution needs both the dependency path and the module's public export metadata.
pub(crate) struct PublicExportResolutionInput<'a> {
    pub(crate) consumer_file: &'a PathId,
    pub(crate) header_path: &'a PathId,
    pub(crate) source_package_public_exports: &'a FxHashMap<String, FxHashSet<PublicExportEntry>>,
    pub(crate) file_package_membership: &'a FxHashMap<PathId, String>,
    pub(crate) module_root_public_exports: &'a FxHashMap<PathId, FxHashSet<PublicExportEntry>>,
    pub(crate) file_module_membership: &'a FxHashMap<PathId, PathId>,
    pub(crate) module_root_boundaries: &'a [ModuleRootBoundary],
    pub(crate) string_table: &'a StringTable,
    pub(crate) path_fork: &'a mut PathInternerFork,
}

/// Attempt to resolve a dependency through a source-backed package or module-root public surface.
///
/// WHAT: checks whether the dependency path starts with a known package prefix or module root,
/// and whether the consumer is outside that module. If so, looks up the symbol name in the
/// public surface's exported entries.
/// Module-root boundary paths that exceed path-table capacity are an `Err`, not a lookup miss.
pub(crate) fn resolve_public_export_boundary(
    input: &mut PublicExportResolutionInput<'_>,
) -> Result<Option<PublicExportLookupResult>, DiagnosticDraft> {
    // Try cross-package public export resolution first.
    if let Some(result) = try_resolve_package_public_export(input) {
        return Ok(Some(result));
    }

    // Try cross-module-root public export resolution.
    try_resolve_module_root_public_export(input)
}

/// Cross-package public export lookup.
///
/// WHAT: when a dependency path starts with a package prefix and the consumer is outside that
/// package, the symbol must be exported by the module's root-file public surface.
fn try_resolve_package_public_export(
    input: &mut PublicExportResolutionInput<'_>,
) -> Option<PublicExportLookupResult> {
    let mut components_buf = Vec::new();
    let components = input
        .path_fork
        .resolve_components(*input.header_path, &mut components_buf);

    let (package_prefix, prefix_len) = match_package_prefix(
        input.source_package_public_exports.keys(),
        components,
        input.string_table,
    )?;

    // Internal dependencies within the same package use normal file-based resolution.
    let consumer_package = input.file_package_membership.get(input.consumer_file);
    if consumer_package == Some(package_prefix) {
        return Some(PublicExportLookupResult::NotAPublicExportBoundary(
            *input.header_path,
        ));
    }

    // Dependencies from outside the source-backed package must request exactly one public symbol from the
    // public root. Extra path components are implementation details, not part of the public API.
    if components.len() != prefix_len + 1 {
        return Some(PublicExportLookupResult::NotExported {
            public_surface_name: package_prefix.clone(),
            public_surface_type: PublicExportSurfaceType::SourcePackage,
        });
    }

    let symbol_name = components[prefix_len];
    let exports = input.source_package_public_exports.get(package_prefix)?;
    for entry in exports {
        // This lane answers root-level public lookup; nested-route members are published by
        // their own route and must not acquire a flat package name.
        if entry.route.is_none() && entry.export_name == symbol_name {
            match &entry.target {
                PublicExportTarget::SourceDeclaration { path } => {
                    return Some(PublicExportLookupResult::ExportedSource { path: *path });
                }
                PublicExportTarget::ProviderSelection {
                    selection,
                    source_name,
                    diagnostic_path,
                } => {
                    return Some(PublicExportLookupResult::ExportedProviderSelection {
                        selection: *selection,
                        local_path: *input.header_path,
                        source_name: *source_name,
                        diagnostic_path: *diagnostic_path,
                    });
                }
                PublicExportTarget::External(symbol_id) => {
                    return Some(PublicExportLookupResult::ExportedExternal {
                        symbol_id: *symbol_id,
                    });
                }
            }
        }
    }

    Some(PublicExportLookupResult::NotExported {
        public_surface_name: package_prefix.clone(),
        public_surface_type: PublicExportSurfaceType::SourcePackage,
    })
}

/// Derive the canonical module-boundary path for a dependency authored from `consumer_file`.
///
/// WHAT: prepends the consumer module root's public dependency prefix (relative to the entry root)
/// to the authored dependency path components. For an entry-root consumer the prefix is empty, so
/// ordinary `@child` stays unchanged. For a nested module consumer, `@child` becomes
/// `<consumer-prefix>/child`, which is the canonical module-root-relative interpretation.
/// WHY: direct-selection and namespace dependencies share one boundary classification algorithm.
///      Centralising the derivation prevents the physical-parent or `@./` interpretation from
///      reappearing in a sibling owner.
pub(super) fn effective_module_boundary_path(
    consumer_file: &PathId,
    dependency_path: &PathId,
    file_module_membership: &FxHashMap<PathId, PathId>,
    module_root_boundaries: &[ModuleRootBoundary],
    path_fork: &mut PathInternerFork,
) -> Result<PathId, DiagnosticDraft> {
    let module_root = file_module_membership.get(consumer_file).copied();
    let prefix = module_root
        .and_then(|root| {
            module_root_boundaries
                .iter()
                .find(|boundary| boundary.module_root == root)
                .map(|boundary| boundary.dependency_prefix)
        })
        .unwrap_or(PathId::ROOT);
    let mut scratch = Vec::new();
    path_fork
        .try_join(prefix, *dependency_path, &mut scratch)
        .ok_or_else(token_lexical::logical_path_capacity)
}

/// Cross-module-root public export lookup.
///
/// WHAT: when a dependency path targets a regular module root under the entry root and the
fn try_resolve_module_root_public_export(
    input: &mut PublicExportResolutionInput<'_>,
) -> Result<Option<PublicExportLookupResult>, DiagnosticDraft> {
    if input.module_root_boundaries.is_empty() {
        return Ok(None);
    }

    let mut components_buf = Vec::new();
    let components = input
        .path_fork
        .resolve_components(*input.header_path, &mut components_buf);
    if components.is_empty() {
        return Ok(None);
    }
    let effective_path = effective_module_boundary_path(
        input.consumer_file,
        input.header_path,
        input.file_module_membership,
        input.module_root_boundaries,
        input.path_fork,
    )?;

    Ok(lookup_module_root_public_export(input, effective_path))
}

/// The caller has matched the module prefix. Require the whole remaining path to
/// match one declared route; a suffix alone must not expose a nested export.
pub(super) fn matches_facade_route(
    paths: &PathInternerFork,
    prefix: PathId,
    provider: PathId,
    route: Option<PathId>,
) -> bool {
    match route {
        None => provider == prefix,
        Some(route) => {
            paths.depth(provider).checked_sub(paths.depth(prefix)) == Some(paths.depth(route))
                && paths.ends_with(provider, route)
        }
    }
}

/// Discovery stops at the first child below the consumer. Any remaining
/// components are a route on that facade, even if a grandchild has the same path.
pub(super) fn visible_child_prefix(
    boundaries: &[ModuleRootBoundary],
    paths: &PathInternerFork,
    authored: PathId,
    effective: PathId,
) -> Option<PathId> {
    let consumer_depth = paths.depth(effective) - paths.depth(authored);
    boundaries
        .iter()
        .map(|boundary| boundary.dependency_prefix)
        .filter(|&prefix| {
            paths.depth(prefix) > consumer_depth && paths.starts_with(effective, prefix)
        })
        .min_by_key(|&prefix| paths.depth(prefix))
}

/// Synthetic discovery enters a descendant through its normal facade, even from a support
/// consumer. Scoped support and registered packages already carry a resolved provider interface.
pub(super) fn is_selected_child_surface(boundary: &ModuleRootBoundary, child: PathId) -> bool {
    boundary.dependency_prefix == child && boundary.surface == ModuleRootRole::Normal
}

/// Resolve public declarations on the visible facade, not its descendants.
fn lookup_module_root_public_export(
    input: &mut PublicExportResolutionInput<'_>,
    effective_path: PathId,
) -> Option<PublicExportLookupResult> {
    let provider = input.path_fork.parent(effective_path)?;
    let authored = input.path_fork.parent(*input.header_path)?;
    let child = visible_child_prefix(
        input.module_root_boundaries,
        input.path_fork,
        authored,
        provider,
    );
    for boundary in input.module_root_boundaries {
        if child.map_or_else(
            || {
                input
                    .path_fork
                    .starts_with(provider, boundary.dependency_prefix)
            },
            |prefix| is_selected_child_surface(boundary, prefix),
        ) {
            // Internal dependencies within the same module root use normal resolution.
            let consumer_root = input.file_module_membership.get(input.consumer_file);
            if consumer_root == Some(&boundary.module_root) {
                return Some(PublicExportLookupResult::NotAPublicExportBoundary(
                    effective_path,
                ));
            }

            // Named module roots use the root path as their public API prefix. The entry root
            // has no prefix, so its public re-exports stay addressable at their real
            // source paths, but arbitrary paths with the same final name must not match.
            let exports = input.module_root_public_exports.get(&boundary.root_file);
            if child.is_none() && exports.is_none() {
                return None;
            }
            // A selected child with no export entries still owns the path. Do not let an
            // ordinary file with a matching suffix stand in for the empty facade.
            let exports = exports.into_iter().flatten();

            if boundary.dependency_prefix == PathId::ROOT {
                // The entry root has no module prefix. Source declarations retain their
                // canonical path matching below; provider selections have no source path by
                // design, so their public API name is the only semantic lookup key available.
                if input.path_fork.depth(effective_path) == 1 {
                    let public_name = input.path_fork.component(effective_path)?;
                    for entry in exports.clone() {
                        if entry.route.is_some() || entry.export_name != public_name {
                            continue;
                        }

                        match &entry.target {
                            PublicExportTarget::ProviderSelection {
                                selection,
                                source_name,
                                diagnostic_path,
                            } => {
                                return Some(PublicExportLookupResult::ExportedProviderSelection {
                                    selection: *selection,
                                    local_path: effective_path,
                                    source_name: *source_name,
                                    diagnostic_path: *diagnostic_path,
                                });
                            }
                            PublicExportTarget::External(symbol_id) => {
                                return Some(PublicExportLookupResult::ExportedExternal {
                                    symbol_id: *symbol_id,
                                });
                            }
                            PublicExportTarget::SourceDeclaration { .. } => {}
                        }
                    }
                }

                for entry in exports {
                    if entry.route.is_some() {
                        continue;
                    }
                    if let Some(path) = entry.target.source_path()
                        && suffix_matches_with_optional_source_extension(
                            path,
                            &effective_path,
                            input.string_table,
                            &*input.path_fork,
                        )
                    {
                        return Some(PublicExportLookupResult::ExportedSource { path: *path });
                    }
                }

                return Some(PublicExportLookupResult::NotExported {
                    public_surface_name: input.path_fork.render_portable(
                        boundary.dependency_prefix,
                        input.string_table,
                        &mut Vec::new(),
                    ),
                    public_surface_type: PublicExportSurfaceType::ModuleRoot,
                });
            }

            let symbol_name = input.path_fork.component(effective_path)?;
            let mut has_route = provider == boundary.dependency_prefix;
            for entry in exports {
                if has_route && entry.export_name != symbol_name {
                    continue;
                }
                if !matches_facade_route(
                    input.path_fork,
                    boundary.dependency_prefix,
                    provider,
                    entry.route,
                ) {
                    continue;
                }
                has_route = true;
                if entry.export_name == symbol_name {
                    match &entry.target {
                        PublicExportTarget::SourceDeclaration { path } => {
                            return Some(PublicExportLookupResult::ExportedSource { path: *path });
                        }
                        PublicExportTarget::ProviderSelection {
                            selection,
                            source_name,
                            diagnostic_path,
                        } => {
                            return Some(PublicExportLookupResult::ExportedProviderSelection {
                                selection: *selection,
                                local_path: effective_path,
                                source_name: *source_name,
                                diagnostic_path: *diagnostic_path,
                            });
                        }
                        PublicExportTarget::External(symbol_id) => {
                            return Some(PublicExportLookupResult::ExportedExternal {
                                symbol_id: *symbol_id,
                            });
                        }
                    }
                }
            }
            if !has_route {
                return Some(PublicExportLookupResult::UnpublishedRoute);
            }
            return Some(PublicExportLookupResult::NotExported {
                public_surface_name: input.path_fork.render_portable(
                    boundary.dependency_prefix,
                    input.string_table,
                    &mut Vec::new(),
                ),
                public_surface_type: PublicExportSurfaceType::ModuleRoot,
            });
        }
    }

    None
}

/// Input bundle for source-backed package boundary checking.
pub(crate) struct SourcePackageBoundaryCheckInput<'a> {
    pub(crate) consumer_file: &'a PathId,
    pub(crate) target_file: &'a PathId,
    pub(crate) requested_path: &'a PathId,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) file_package_membership: &'a FxHashMap<PathId, String>,
    pub(crate) source_package_root_files: &'a FxHashMap<String, PathId>,
    pub(crate) string_table: &'a mut StringTable,
}

/// Enforces source-backed package public-surface privacy for concrete source-file dependencies.
///
/// WHAT: after normal source resolution reaches a file inside a source-backed package, an consumer
/// outside that package may only dependency the package's prepared root file. Grouped public symbol
/// dependencies should already have resolved through `resolve_public_export_boundary`.
pub(crate) fn check_source_package_boundary(
    input: SourcePackageBoundaryCheckInput<'_>,
) -> BoundaryCheckResult<()> {
    let Some(target_package) = input.file_package_membership.get(input.target_file) else {
        return Ok(());
    };

    let consumer_package = input.file_package_membership.get(input.consumer_file);
    if consumer_package.map(String::as_str) == Some(target_package.as_str()) {
        return Ok(());
    }

    if input
        .source_package_root_files
        .get(target_package)
        .is_some_and(|root_file| input.target_file == root_file)
    {
        return Ok(());
    }

    let public_surface_name_id = input.string_table.intern(target_package);
    Err(imports::not_exported_by_public_surface(
        *input.requested_path,
        public_surface_name_id,
        ImportPublicSurfaceType::SourcePackage,
        input.span,
    ))
}

/// Input bundle for module boundary checking.
pub(crate) struct ModuleBoundaryCheckInput<'a> {
    pub(crate) consumer_file: &'a PathId,
    pub(crate) target_file: &'a PathId,
    pub(crate) symbol_path: &'a PathId,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) file_module_membership: &'a FxHashMap<PathId, PathId>,
    pub(crate) module_root_public_exports: &'a FxHashMap<PathId, FxHashSet<PublicExportEntry>>,
}

/// Enforces module-private boundaries for cross-module-root dependencies.
///
/// WHAT: after a dependency resolves to a concrete source file, if the consumer and target are in
/// different module roots, the symbol must be exported by the target module's public root.
/// WHY: ordinary source declarations are bindable inside one module, but cross-module dependencies
/// must use the target module's explicit public export surface.
pub(crate) fn check_module_boundary(
    input: ModuleBoundaryCheckInput<'_>,
) -> BoundaryCheckResult<()> {
    let consumer_root = input.file_module_membership.get(input.consumer_file);
    let target_root = input.file_module_membership.get(input.target_file);

    // Skip if either file has no module root membership (e.g., source-backed packages handled separately).
    let (Some(consumer_root), Some(target_root)) = (consumer_root, target_root) else {
        return Ok(());
    };

    // Same module root: no boundary.
    if consumer_root == target_root {
        return Ok(());
    }

    if input
        .module_root_public_exports
        .contains_key(input.target_file)
    {
        return Err(diagnostics::cross_module_dependency_not_exported(
            input.symbol_path,
            input.span,
        ));
    }

    // Target module has no public root surface.
    Err(diagnostics::missing_module_root_public_surface(
        input.symbol_path,
        input.span,
    ))
}

#[cfg(test)]
#[path = "tests/public_export_resolution_tests.rs"]
mod tests;
