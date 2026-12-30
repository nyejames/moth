//! Public export and file-membership data for header dependencies.
//!
//! WHAT: derives source-backed package and module-root public export maps from parsed headers and
//! public dependency records.
//! WHY: header binding environment preparation needs a single header-owned view of which declarations are
//! exposed across module-root boundaries and which source files belong to each boundary.
//!
//! ## Export map construction
//!
//! Public exports come from two sources:
//! 1. Authored headers marked with `$export` in the module-root file.
//! 2. Public direct-selection dependency records marked with `$export`.
//!
//! Because public dependencies may re-export symbols from other module roots, construction is
//! two-pass:
//! - Pass 1 collects all public authored declarations for every root file.
//! - Pass 2 resolves public dependencies against the completed authored export maps.

use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceResolutions;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api;
use crate::compiler_frontend::compiler_messages::diagnostics::families::imports;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::{
    CapacityResource, ImportPublicSurfaceType, InvalidDependencyClauseReason,
    InvalidImportPathReason, InvalidReceiverDeclarationReason, SourceSpanCapacityResource,
};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::binding_environment::{
    DependencyTargetResolutionInput, ExternalPackageSymbolLookup,
    ExternalPackageSymbolResolutionInput, ModuleBoundaryCheckInput, PublicExportLookupResult,
    PublicExportResolutionInput, PublicExportSurfaceType, ResolvedDependencyTarget,
    SourcePackageBoundaryCheckInput, check_module_boundary, check_source_package_boundary,
    provider_public_surface_diagnostic, resolve_dependency_target, resolve_external_package_symbol,
    resolve_public_export_boundary,
};
use crate::compiler_frontend::headers::module_symbols::{
    ModuleRootBoundary, ModuleSymbols, PublicExportEntry, PublicExportTarget,
};
use crate::compiler_frontend::headers::types::{DependencySelection, Header, HeaderParseFailure};
use crate::compiler_frontend::paths::path_resolution::ProjectPathResolver;
use crate::compiler_frontend::project_globals::is_project_globals_dependency;
use crate::compiler_frontend::public_interface::SourceProviderDependencySet;
use crate::compiler_frontend::semantic_identity::ModuleRootRole;
use crate::compiler_frontend::source::{SourceDatabase, SourceSpan};
use crate::compiler_frontend::style_directives::PublicExportRouteOperand;
use crate::compiler_frontend::symbols::identifier_policy::compiler_owned_name_collision;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternError, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

use rustc_hash::{FxHashMap, FxHashSet};
use std::path::Path;

/// Two-lane result for public export and membership construction.
///
/// WHAT: keeps the public export build/pass family on one small error boundary that separates
///       authored-source diagnostics from internal compiler-state failures.
/// WHY: public export construction carries structured diagnostics through many successful
///      build steps without inlining the large diagnostic value at every return, while
///      infrastructure failures abort through the typed lane.
type PublicExportDataResult<T> = Result<T, HeaderParseFailure>;

/// Context for resolving one public dependency selection.
///
/// WHAT: carries the completed module facts and selected-name identity through provider-backed or
///       ordinary public-export resolution.
/// WHY: public-export construction has one semantic owner for this resolution boundary; keeping
///      its inputs named prevents the pass from growing a positional parameter list.
struct PublicExportDependencyResolutionInput<'a, 'provider> {
    module_symbols: &'a ModuleSymbols,
    dependency: &'a crate::compiler_frontend::headers::types::RetainedDependencyClause,
    selection: &'a DependencySelection,
    selection_index: usize,
    exporting_source: &'a PathId,
    source_files: &'a SourceDatabase,
    external_package_registry: &'a ExternalPackageRegistry,
    source_provider_dependencies: &'a SourceProviderDependencySet<'provider>,
    external_imports: ExternalImportSourceResolutions<'a>,
    string_table: &'a mut StringTable,
    path_fork: &'a mut PathInternerFork,
}

/// Intern one filesystem-derived public-surface path without losing path components.
///
/// Public-export construction sees several logical, canonical and module-root paths, but they all
/// share the same exact-identity contract. Capacity exhaustion maps to the typed source
/// capacity diagnostic; only non-UTF-8 spellings stay infrastructure.
fn intern_public_surface_path(
    path: &Path,
    path_role: &str,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> PublicExportDataResult<PathId> {
    path_fork
        .try_intern_filesystem_path(path, string_table)
        .map_err(|error| match error {
            PathInternError::NonUtf8(non_utf8) => HeaderParseFailure::Infrastructure(
                InfrastructureFailure::filesystem(
                    CompilerStage::HeaderParsing,
                    &non_utf8.path,
                    format!(
                        "{path_role} {path:?} contains a non-UTF-8 component; Moth identity requires UTF-8 paths."
                    ),
                ),
            ),
            PathInternError::TableFull => HeaderParseFailure::Diagnostic(
                token_lexical::source_span_capacity(0, u32::MAX, SourceSpanCapacityResource::LogicalPath, None),
            ),
            PathInternError::BaseMismatch { .. } => HeaderParseFailure::Infrastructure(
                InfrastructureFailure::internal(CompilerStage::HeaderParsing,
                    "logical path merge base is not a structural prefix of the destination table",
                ),
            ),
        })
}

/// Whether a header is a public authored module-root export.
///
/// WHAT: only declarations marked public with `$export` in an export-capable module root become
///       public export entries. The shared declaration gate also excludes source `$config`
///       contract shells, which are resolved before ordinary declarations exist.
/// WHY: the stage-local file-role and export-mode policy remains here while declaration-kind and
///       contract-shell eligibility stay centralized on `HeaderKind`.
fn is_authored_public_export(header: &Header) -> bool {
    header.file_role.is_export_capable()
        && header.export_mode.is_public()
        && header.kind.is_authored_public_export_declaration()
}

/// Build public export maps and file package/module membership from parsed headers and the path
/// resolver.
#[allow(
    clippy::too_many_arguments,
    reason = "public export building keeps mutable symbols, headers, resolver, source database, registry, provider dependencies, and mutable string/path state as separate borrows"
)]
pub(super) fn build_public_exports(
    module_symbols: &mut ModuleSymbols,
    headers: &[Header],
    resolver: &ProjectPathResolver,
    source_files: &SourceDatabase,
    external_package_registry: &ExternalPackageRegistry,
    source_provider_dependencies: &SourceProviderDependencySet<'_>,
    external_imports: ExternalImportSourceResolutions<'_>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> PublicExportDataResult<()> {
    // Pass 1: collect public authored declarations for all root files.
    let source_package_locations = build_source_package_public_exports(
        module_symbols,
        headers,
        resolver,
        string_table,
        path_fork,
    )?;
    let module_root_locations = build_module_root_public_exports_pass1(
        module_symbols,
        headers,
        resolver,
        source_files,
        string_table,
        path_fork,
    )?;

    // Membership does not depend on dependency resolution.
    build_source_package_membership(
        module_symbols,
        resolver,
        source_files,
        string_table,
        path_fork,
    )?;
    build_module_root_membership(
        module_symbols,
        resolver,
        source_files,
        string_table,
        path_fork,
    )?;

    // Pass 2: resolve `$export`-marked dependencies against the completed authored export maps.
    build_source_package_public_dependencies(
        module_symbols,
        source_package_locations,
        resolver,
        source_files,
        external_package_registry,
        source_provider_dependencies,
        external_imports,
        string_table,
        path_fork,
    )?;
    build_module_root_public_dependencies(
        module_symbols,
        module_root_locations,
        source_files,
        external_package_registry,
        source_provider_dependencies,
        external_imports,
        string_table,
        path_fork,
    )?;

    Ok(())
}

fn build_source_package_public_exports(
    module_symbols: &mut ModuleSymbols,
    headers: &[Header],
    resolver: &ProjectPathResolver,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> PublicExportDataResult<FxHashMap<String, PublicExportLocations>> {
    let mut export_locations = FxHashMap::default();
    for (prefix, root_file) in resolver.source_package_public_surface_files() {
        let root_file_logical = resolver.logical_path_for_canonical_file(root_file)?;
        let root_file_interned = intern_public_surface_path(
            &root_file_logical,
            "Source package root file logical path",
            string_table,
            path_fork,
        )?;

        let mut collector = PublicExportCollector::default();

        module_symbols
            .file_package_membership
            .insert(root_file_interned, prefix.clone());
        module_symbols
            .source_package_root_files
            .insert(prefix.clone(), root_file_interned);

        for header in headers {
            if module_symbols
                .source_path_for_header(header)
                .expect("header body range has no prepared source-path identity")
                != root_file_interned
            {
                continue;
            }

            if !is_authored_public_export(header) {
                continue;
            }
            if let Some(export_name) = path_fork.component(header.declaration_path)
                && let Some(name_span) = header.name_span
            {
                reject_source_receiver_method_export(
                    module_symbols,
                    &header.declaration_path,
                    Some(name_span),
                )?;
                collector.insert(
                    header.export_mode.route(),
                    export_name,
                    PublicExportTarget::SourceDeclaration {
                        path: header.declaration_path,
                    },
                    Some(name_span),
                    string_table,
                )?;
            }
        }

        let (exports, locations) = collector.into_parts();
        export_locations.insert(prefix.clone(), locations);
        module_symbols
            .source_package_public_exports
            .insert(prefix.clone(), exports);
    }

    Ok(export_locations)
}

#[allow(
    clippy::too_many_arguments,
    reason = "source package dependency building keeps mutable symbols, export locations, resolver, registry, provider dependencies, resolution table, and mutable string/path state as separate borrows"
)]
fn build_source_package_public_dependencies(
    module_symbols: &mut ModuleSymbols,
    mut export_locations: FxHashMap<String, PublicExportLocations>,
    resolver: &ProjectPathResolver,
    source_files: &SourceDatabase,
    external_package_registry: &ExternalPackageRegistry,
    source_provider_dependencies: &SourceProviderDependencySet<'_>,
    external_imports: ExternalImportSourceResolutions<'_>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> PublicExportDataResult<()> {
    for (prefix, root_file) in resolver.source_package_public_surface_files() {
        let root_file_logical = resolver.logical_path_for_canonical_file(root_file)?;
        let root_file_interned = intern_public_surface_path(
            &root_file_logical,
            "Source package root file logical path",
            string_table,
            path_fork,
        )?;

        let current_exports = module_symbols
            .source_package_public_exports
            .get(prefix)
            .cloned()
            .unwrap_or_default();
        let mut collector =
            PublicExportCollector::from_existing(current_exports, export_locations.remove(prefix));

        if let Some(dependencies) = module_symbols
            .file_dependency_clauses_by_source
            .get(&root_file_interned)
        {
            for dependency in dependencies {
                if !dependency.export_mode.is_public() {
                    continue;
                }

                let selections =
                    module_symbols.selections_for_clause(&root_file_interned, dependency)?;
                for (selection_index, selection) in selections.iter().enumerate() {
                    let export_name = public_export_name(selection);
                    let target = resolve_public_export_dependency_or_provider(
                        PublicExportDependencyResolutionInput {
                            module_symbols,
                            dependency,
                            selection,
                            selection_index,
                            exporting_source: &root_file_interned,
                            source_files,
                            external_package_registry,
                            source_provider_dependencies,
                            external_imports,
                            string_table,
                            path_fork,
                        },
                    )?;

                    reject_public_export_target_if_source_receiver_method(
                        module_symbols,
                        &target,
                        Some(selection.source_span),
                    )?;
                    collector.insert(
                        dependency.export_mode.route(),
                        export_name,
                        target,
                        Some(
                            selection
                                .local_alias()
                                .map_or(selection.source_span, |alias| alias.span),
                        ),
                        string_table,
                    )?;
                }
            }
        }

        module_symbols
            .source_package_public_exports
            .insert(prefix.clone(), collector.exports);
    }

    Ok(())
}
// --------------------------
//  Module-root public exports
// --------------------------
fn build_module_root_public_exports_pass1(
    module_symbols: &mut ModuleSymbols,
    headers: &[Header],
    resolver: &ProjectPathResolver,
    source_files: &SourceDatabase,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> PublicExportDataResult<FxHashMap<PathId, PublicExportLocations>> {
    let mut export_locations = FxHashMap::default();
    let mut collectors: FxHashMap<PathId, PublicExportCollector> = FxHashMap::default();
    let mut module_root_boundaries =
        build_module_root_boundaries(resolver, string_table, path_fork)?;
    module_root_boundaries
        .sort_by_key(|boundary| std::cmp::Reverse(path_fork.depth(boundary.dependency_prefix)));
    module_symbols.module_root_boundaries = module_root_boundaries;

    for header in headers {
        let Some(canonical_path) = module_symbols
            .source_record(
                &module_symbols
                    .source_path_for_header(header)
                    .expect("header body range has no prepared source-path identity"),
                source_files,
            )
            .and_then(|record| record.canonical_os_path.as_deref())
        else {
            continue;
        };
        let Some(module_root) = resolver.module_root_for_file(canonical_path) else {
            continue;
        };

        let module_root_interned =
            intern_public_surface_path(&module_root, "Module root path", string_table, path_fork)?;
        let logical = module_symbols
            .source_path_for_header(header)
            .expect("header body range has no prepared source-path identity");
        let canonical = logical;
        let is_module_root_file = module_symbols
            .file_roles_by_source
            .get(&logical)
            .is_some_and(|role| role.is_module_root());

        module_symbols
            .file_module_membership
            .insert(logical, module_root_interned);
        module_symbols
            .file_module_membership
            .insert(canonical, module_root_interned);

        if is_module_root_file
            && is_authored_public_export(header)
            && let Some(export_name) = path_fork.component(header.declaration_path)
            && let Some(name_span) = header.name_span
        {
            reject_source_receiver_method_export(
                module_symbols,
                &header.declaration_path,
                Some(name_span),
            )?;
            collectors.entry(logical).or_default().insert(
                header.export_mode.route(),
                export_name,
                PublicExportTarget::SourceDeclaration {
                    path: header.declaration_path,
                },
                Some(name_span),
                string_table,
            )?;
        }
    }

    for (logical, collector) in collectors {
        let (exports, locations) = collector.into_parts();
        module_symbols
            .module_root_public_exports
            .insert(logical, exports);
        export_locations.insert(logical, locations);
    }

    Ok(export_locations)
}
#[allow(
    clippy::too_many_arguments,
    reason = "root dependency building keeps mutable symbols, export locations, resolver, source database, registry, provider dependencies, and mutable string/path state as separate borrows"
)]
fn build_module_root_public_dependencies(
    module_symbols: &mut ModuleSymbols,
    mut export_locations: FxHashMap<PathId, PublicExportLocations>,
    source_files: &SourceDatabase,
    external_package_registry: &ExternalPackageRegistry,
    source_provider_dependencies: &SourceProviderDependencySet<'_>,
    external_imports: ExternalImportSourceResolutions<'_>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> PublicExportDataResult<()> {
    let facade_pairs = module_symbols.collect_receiver_selection_facade_pairs();
    let paired_facades = facade_pairs
        .iter()
        .flat_map(|&(normal, support)| [normal, support])
        .collect::<FxHashSet<_>>();
    let mut root_sources: Vec<_> = module_symbols
        .file_dependency_clauses_by_source
        .keys()
        .filter(|source_file| {
            module_symbols
                .file_roles_by_source
                .get(*source_file)
                .is_some_and(|role| role.is_export_capable())
        })
        .copied()
        .collect();

    // A flattened facade can re-export a descendant's clause-only route. Such
    // cross-module edges always descend, so finish the deepest surfaces first.
    root_sources.sort_by_key(|&root| std::cmp::Reverse(path_fork.depth(root)));
    for root_source in root_sources {
        let dependencies = module_symbols
            .file_dependency_clauses_by_source
            .get(&root_source)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for dependency in dependencies {
            if !dependency.export_mode.is_public()
                || !is_project_globals_dependency(
                    dependency.dependency.path,
                    &*path_fork,
                    string_table,
                )
            {
                continue;
            }
            let clause_kind = dependency.binding.clause_kind();
            return Err(HeaderParseFailure::Diagnostic(
                project_config::invalid_dependency_clause(
                    clause_kind,
                    InvalidDependencyClauseReason::ProjectGlobalsReexportNotAllowed,
                    Some(dependency.dependency.span),
                ),
            ));
        }

        let current_exports = module_symbols
            .module_root_public_exports
            .get(&root_source)
            .cloned()
            .unwrap_or_default();
        let mut collector = PublicExportCollector::from_existing(
            current_exports,
            export_locations.remove(&root_source),
        );

        for dependency in dependencies {
            if !dependency.export_mode.is_public() {
                continue;
            }

            let selections = module_symbols.selections_for_clause(&root_source, dependency)?;
            for (selection_index, selection) in selections.iter().enumerate() {
                let export_name = public_export_name(selection);
                let target = resolve_public_export_dependency_or_provider(
                    PublicExportDependencyResolutionInput {
                        module_symbols,
                        dependency,
                        selection,
                        selection_index,
                        exporting_source: &root_source,
                        source_files,
                        external_package_registry,
                        source_provider_dependencies,
                        external_imports,
                        string_table,
                        path_fork,
                    },
                )?;

                reject_public_export_target_if_source_receiver_method(
                    module_symbols,
                    &target,
                    Some(selection.source_span),
                )?;
                collector.insert(
                    dependency.export_mode.route(),
                    export_name,
                    target,
                    Some(
                        selection
                            .local_alias()
                            .map_or(selection.source_span, |alias| alias.span),
                    ),
                    string_table,
                )?;
            }
        }

        let (exports, locations) = collector.into_parts();
        module_symbols
            .module_root_public_exports
            .insert(root_source, exports);
        if paired_facades.contains(&root_source) {
            export_locations.insert(root_source, locations);
        }
    }

    // Keep only the source sites the paired-method comparison can cite. The selector itself
    // remains separate from ordinary bindings and contributes no discovery or order edges.
    for root in paired_facades {
        let Some(locations) = export_locations.remove(&root) else {
            continue;
        };
        let exports = &module_symbols.module_root_public_exports[&root];
        let mut sites = FxHashMap::default();
        for entry in exports {
            let Some(path) = entry.target.source_path() else {
                continue;
            };
            if !module_symbols.nominal_type_paths.contains(path) {
                continue;
            }
            let key = PublicExportKey {
                route: entry.route,
                export_name: entry.export_name,
            };
            if let Some(&span) = locations.get(&key) {
                sites
                    .entry(*path)
                    .and_modify(|first: &mut SourceSpan| *first = (*first).min(span))
                    .or_insert(span);
            }
        }
        if !sites.is_empty() {
            module_symbols
                .paired_nominal_export_sites
                .insert(root, sites);
        }
    }
    module_symbols.receiver_selection_facade_pairs = facade_pairs;

    Ok(())
}

fn resolve_public_export_dependency_or_provider(
    input: PublicExportDependencyResolutionInput<'_, '_>,
) -> PublicExportDataResult<PublicExportTarget> {
    let PublicExportDependencyResolutionInput {
        module_symbols,
        dependency,
        selection,
        selection_index,
        exporting_source,
        source_files,
        external_package_registry,
        external_imports,
        source_provider_dependencies,
        string_table,
        path_fork,
    } = input;

    if let Some(resolved_clause) =
        source_provider_dependencies.resolve_clause(dependency.dependency.dependency_shell_id)
    {
        let provider_id = resolved_clause.provider;
        let provider_route = resolved_clause.route;
        let provider_name = string_table.resolve(selection.source_name);
        let provider_view = source_provider_dependencies.binding_view(provider_id)?;
        let diagnostic_path = path_fork
            .try_intern_child(dependency.dependency.path, selection.source_name)
            .ok_or_else(|| {
                HeaderParseFailure::Diagnostic(token_lexical::compiler_capacity_exceeded(
                    CapacityResource::PathNodes,
                    Some(selection.source_span),
                ))
            })?;

        if provider_view
            .exported_origin(provider_route, provider_name)
            .is_none()
            && provider_view
                .binding_export(provider_route, provider_name)
                .is_none()
        {
            let interface = source_provider_dependencies.interface(provider_id)?;
            return Err(HeaderParseFailure::Diagnostic(
                provider_public_surface_diagnostic(
                    &diagnostic_path,
                    interface,
                    Some(selection.source_span),
                    string_table,
                ),
            ));
        }

        return Ok(PublicExportTarget::ProviderSelection {
            selection: dependency.selection_id(
                module_symbols
                    .dependency_selections_by_source
                    .get(exporting_source)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]),
                selection_index,
            )?,
            source_name: selection.source_name,
            diagnostic_path,
        });
    }
    if dependency.dependency.provider_target.is_none()
        && matches!(
            dependency.dependency.target,
            crate::compiler_frontend::headers::dependency_target::DependencyTargetKind::ExternalProvider { .. }
        )
    {
        return Err(HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(CompilerStage::HeaderParsing,
            "external provider dependency is missing its checked target fact",
        )));
    }
    if let Some(provider_target) = dependency.dependency.provider_target.as_ref()
        && let Some(resolved) = external_imports.get_for_source(
            source_files,
            dependency.dependency.dependency_shell_id.source,
            provider_target.raw_prefix(),
        )
    {
        if !provider_target.remaining_components().is_empty() {
            return Err(HeaderParseFailure::Diagnostic(
                imports::direct_symbol_path_import(
                    dependency.dependency.path,
                    Some(dependency.dependency.span),
                ),
            ));
        }
        let package = external_package_registry
            .get_package_by_id(resolved.package_id)
            .ok_or_else(|| {
                HeaderParseFailure::Diagnostic(imports::missing_import_target(
                    dependency.dependency.path,
                    Some(dependency.dependency.span),
                ))
            })?;
        if !package.source_bindable() {
            return Err(HeaderParseFailure::Diagnostic(
                imports::invalid_import_path(
                    dependency.dependency.path,
                    InvalidImportPathReason::ImplicitPackage,
                    Some(dependency.dependency.span),
                ),
            ));
        }
        let symbol_name = string_table.resolve(selection.source_name);
        let Some(symbol_id) =
            external_package_registry.resolve_package_symbol(&package.path, symbol_name)
        else {
            let diagnostic_path = path_fork
                .try_intern_child(dependency.dependency.path, selection.source_name)
                .ok_or_else(|| {
                    HeaderParseFailure::Diagnostic(token_lexical::source_span_capacity(
                        0,
                        u32::MAX,
                        SourceSpanCapacityResource::LogicalPath,
                        None,
                    ))
                })?;
            return Err(HeaderParseFailure::Diagnostic(
                imports::missing_import_target(diagnostic_path, Some(selection.source_span)),
            ));
        };
        return Ok(PublicExportTarget::External(symbol_id));
    }

    resolve_public_export_dependency(
        module_symbols,
        dependency,
        selection,
        exporting_source,
        external_package_registry,
        string_table,
        path_fork,
    )
}
fn reject_public_export_target_if_source_receiver_method(
    module_symbols: &ModuleSymbols,
    target: &PublicExportTarget,
    span: Option<SourceSpan>,
) -> PublicExportDataResult<()> {
    match target {
        PublicExportTarget::SourceDeclaration { path } => {
            reject_source_receiver_method_export(module_symbols, path, span)
        }
        // Provider selections are validated before their tagged target is retained. The later
        // namespace consumer repeats the member check as an internal invariant at its binding
        // boundary, where malformed retained state must still fail closed.
        PublicExportTarget::ProviderSelection { .. } => Ok(()),
        PublicExportTarget::External(_) => Ok(()),
    }
}

fn reject_source_receiver_method_export(
    module_symbols: &ModuleSymbols,
    method_path: &PathId,
    span: Option<SourceSpan>,
) -> PublicExportDataResult<()> {
    if module_symbols.receiver_method_paths.contains(method_path) {
        return Err(HeaderParseFailure::Diagnostic(
            generics_traits_api::invalid_receiver_declaration(
                InvalidReceiverDeclarationReason::ReceiverMethodImportOrExportNotAllowed,
                span,
            ),
        ));
    }

    Ok(())
}

// --------------------------
//  Public dependency resolution
// --------------------------

/// Derive the public export name for a root-file dependency.
///
/// WHAT: a direct selection alias wins; otherwise the selected provider-surface name is exported.
fn public_export_name(selection: &DependencySelection) -> StringId {
    selection.local_name()
}

/// Resolve a public dependency to its concrete export target.
///
/// WHAT: tries external package resolution, then public-boundary resolution, then direct source
///       resolution.
/// WHY: public dependencies in a root file re-export the resolved symbol through the module API.
fn resolve_public_export_dependency(
    module_symbols: &ModuleSymbols,
    dependency: &crate::compiler_frontend::headers::parse_file_headers::RetainedDependencyClause,
    selection: &DependencySelection,
    root_file: &PathId,
    external_package_registry: &ExternalPackageRegistry,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> PublicExportDataResult<PublicExportTarget> {
    let selected_path = path_fork
        .try_intern_child(dependency.dependency.path, selection.source_name)
        .ok_or_else(|| {
            HeaderParseFailure::Diagnostic(token_lexical::compiler_capacity_exceeded(
                CapacityResource::PathNodes,
                Some(selection.source_span),
            ))
        })?;

    // 1. Try external package resolution first.
    match resolve_external_package_symbol(ExternalPackageSymbolResolutionInput {
        dependency_path: &selected_path,
        external_package_registry,
        string_table,
        path_fork: &*path_fork,
    }) {
        ExternalPackageSymbolLookup::Found { symbol_id } => {
            return Ok(PublicExportTarget::External(symbol_id));
        }
        ExternalPackageSymbolLookup::ImplicitPackage => {
            return Err(HeaderParseFailure::Diagnostic(
                imports::invalid_import_path(
                    dependency.dependency.path,
                    InvalidImportPathReason::ImplicitPackage,
                    Some(dependency.dependency.span),
                ),
            ));
        }
        ExternalPackageSymbolLookup::PackageFoundSymbolMissing {
            package_path,
            symbol_name,
            candidates,
        } => {
            return Err(HeaderParseFailure::Diagnostic(
                imports::missing_package_symbol(
                    symbol_name,
                    package_path,
                    candidates,
                    Some(selection.source_span),
                ),
            ));
        }
        ExternalPackageSymbolLookup::NoMatch => {}
    }

    let mut source_path = selected_path;
    // 2. Try public export boundary resolution.
    let mut public_boundary_input = PublicExportResolutionInput {
        consumer_file: root_file,
        header_path: &selected_path,
        source_package_public_exports: &module_symbols.source_package_public_exports,
        file_package_membership: &module_symbols.file_package_membership,
        module_root_public_exports: &module_symbols.module_root_public_exports,
        file_module_membership: &module_symbols.file_module_membership,
        module_root_boundaries: &module_symbols.module_root_boundaries,
        string_table,
        path_fork,
    };

    if let Some(public_boundary_result) =
        resolve_public_export_boundary(&mut public_boundary_input)?
    {
        match public_boundary_result {
            PublicExportLookupResult::ExportedSource { path, .. } => {
                return Ok(PublicExportTarget::SourceDeclaration { path });
            }
            PublicExportLookupResult::ExportedProviderSelection {
                selection,
                source_name,
                diagnostic_path,
                ..
            } => {
                return Ok(PublicExportTarget::ProviderSelection {
                    selection,
                    source_name,
                    diagnostic_path,
                });
            }
            PublicExportLookupResult::ExportedExternal { symbol_id } => {
                return Ok(PublicExportTarget::External(symbol_id));
            }
            PublicExportLookupResult::NotExported {
                public_surface_name,
                public_surface_type,
            } => {
                // The entry-root public surface has no public path prefix. While building that root's
                // own public dependencies, root-relative same-module re-exports must still be allowed
                // to fall through to direct source resolution. Normal consumers keep receiving
                // `NotExported` from `prepare_binding_environment`.
                if matches!(public_surface_type, PublicExportSurfaceType::ModuleRoot)
                    && public_surface_name.is_empty()
                {
                    // Intentional fall-through.
                } else {
                    let public_surface_name_id = string_table.intern(&public_surface_name);
                    let diagnostic_public_surface_type = match public_surface_type {
                        PublicExportSurfaceType::SourcePackage => {
                            ImportPublicSurfaceType::SourcePackage
                        }
                        PublicExportSurfaceType::ModuleRoot => ImportPublicSurfaceType::ModuleRoot,
                    };
                    return Err(HeaderParseFailure::Diagnostic(
                        imports::not_exported_by_public_surface(
                            selected_path,
                            public_surface_name_id,
                            diagnostic_public_surface_type,
                            Some(selection.source_span),
                        ),
                    ));
                }
            }
            PublicExportLookupResult::UnpublishedRoute => {
                return Err(HeaderParseFailure::Diagnostic(
                    imports::cross_module_import_not_exported(
                        dependency.dependency.path,
                        Some(dependency.dependency.span),
                    ),
                ));
            }
            PublicExportLookupResult::NotAPublicExportBoundary(path) => source_path = path,
        }
    }

    let target = resolve_dependency_target(DependencyTargetResolutionInput {
        dependency_path: &source_path,
        span: Some(selection.source_span),
        module_file_paths: &module_symbols.module_file_paths,
        dependency_bindable_symbol_paths: &module_symbols.dependency_bindable_source_symbol_paths,
        external_package_registry,
        string_table,
        path_fork: &*path_fork,
    })?;
    match target {
        ResolvedDependencyTarget::Source { symbol_path, .. } => {
            if let Some(target_file) = module_symbols
                .canonical_source_by_symbol_path
                .get(&symbol_path)
            {
                if let Some(diagnostic) =
                    crate::compiler_frontend::headers::binding_environment::cross_file_root_local_declaration(
                        module_symbols,
                        root_file,
                        target_file,
                        &symbol_path,
                        Some(selection.source_span),
                    )
                {
                    return Err(HeaderParseFailure::Diagnostic(diagnostic));
                }

                check_source_package_boundary(SourcePackageBoundaryCheckInput {
                    consumer_file: root_file,
                    target_file,
                    requested_path: &selected_path,
                    span: Some(selection.source_span),
                    file_package_membership: &module_symbols.file_package_membership,
                    source_package_root_files: &module_symbols.source_package_root_files,
                    string_table,
                })?;
                check_module_boundary(ModuleBoundaryCheckInput {
                    consumer_file: root_file,
                    target_file,
                    symbol_path: &symbol_path,
                    span: Some(selection.source_span),
                    file_module_membership: &module_symbols.file_module_membership,
                    module_root_public_exports: &module_symbols.module_root_public_exports,
                })?;
            }

            Ok(PublicExportTarget::SourceDeclaration { path: symbol_path })
        }
        ResolvedDependencyTarget::External { symbol_id } => {
            Ok(PublicExportTarget::External(symbol_id))
        }
    }
}

// --------------------------
//  Public export collection helper
// --------------------------

/// One `(route, exported leaf)` identity inside a single facade's public surface.
///
/// WHAT: the authored route identity (absent for the facade root) plus the exported leaf name.
/// WHY: a public name is unique within its route, not across the whole facade. Distinct routes
///      may publish the same leaf independently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PublicExportKey {
    route: Option<PathId>,
    export_name: StringId,
}

/// Authored export-site spans for one facade, keyed by `(route, leaf)`.
///
/// WHY: the first collection pass hands these spans to the second pass by move, so duplicate
///      diagnostics cite the first authored export site without retaining whole entries.
type PublicExportLocations = FxHashMap<PublicExportKey, SourceSpan>;

/// Accumulates public export entries for one root file and detects duplicate `(route, leaf)`
/// names. Case-only route conflicts are validated once during that facade file's preparation.
#[derive(Default)]
struct PublicExportCollector {
    exports: FxHashSet<PublicExportEntry>,
    seen_exports: PublicExportLocations,
}

impl PublicExportCollector {
    /// Continue collecting into the first pass's entries and authored export sites.
    ///
    /// The set and spans are consumed rather than copied: the second pass owns the first pass's
    /// state until it hands its own back through [`Self::into_parts`].
    fn from_existing(
        exports: FxHashSet<PublicExportEntry>,
        existing_locations: Option<PublicExportLocations>,
    ) -> Self {
        Self {
            exports,
            seen_exports: existing_locations.unwrap_or_default(),
        }
    }

    /// Split the collected entries from their authored diagnostic sites without copying either.
    fn into_parts(self) -> (FxHashSet<PublicExportEntry>, PublicExportLocations) {
        (self.exports, self.seen_exports)
    }

    fn insert(
        &mut self,
        route: Option<PublicExportRouteOperand>,
        export_name: StringId,
        target: PublicExportTarget,
        span: Option<SourceSpan>,
        string_table: &StringTable,
    ) -> PublicExportDataResult<()> {
        if let Some(diagnostic) = compiler_owned_name_collision(export_name, span, string_table) {
            return Err(HeaderParseFailure::Diagnostic(diagnostic));
        }

        let key = PublicExportKey {
            route: route.map(|route| route.path),
            export_name,
        };
        if let Some(first_span) = self.seen_exports.get(&key) {
            return Err(HeaderParseFailure::Diagnostic(
                generics_traits_api::duplicate_public_export(export_name, Some(*first_span), span),
            ));
        }
        if let Some(span) = span {
            self.seen_exports.insert(key, span);
        }
        self.exports.insert(PublicExportEntry {
            route: key.route,
            export_name,
            target,
        });
        Ok(())
    }
}

// --------------------------
//  Membership helpers
// --------------------------

fn build_source_package_membership(
    module_symbols: &mut ModuleSymbols,
    resolver: &ProjectPathResolver,
    source_files: &SourceDatabase,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> PublicExportDataResult<()> {
    let membership_sources: Vec<_> = module_symbols
        .source_ids_by_source
        .keys()
        .copied()
        .collect();

    for source_file in membership_sources {
        let Some(canonical_path) = module_symbols
            .source_record(&source_file, source_files)
            .and_then(|record| record.canonical_os_path.as_ref())
        else {
            continue;
        };
        let Some((membership_prefix, _)) = resolver.source_package_for_file(canonical_path) else {
            continue;
        };

        let canonical_source = intern_public_surface_path(
            canonical_path,
            "Canonical source path",
            string_table,
            path_fork,
        )?;
        module_symbols
            .file_package_membership
            .insert(source_file, membership_prefix.to_owned());
        module_symbols
            .file_package_membership
            .insert(canonical_source, membership_prefix.to_owned());
    }

    Ok(())
}

fn build_module_root_membership(
    module_symbols: &mut ModuleSymbols,
    resolver: &ProjectPathResolver,
    source_files: &SourceDatabase,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> PublicExportDataResult<()> {
    let membership_sources: Vec<_> = module_symbols
        .source_ids_by_source
        .keys()
        .copied()
        .collect();

    for source_file in membership_sources {
        let Some(canonical_path) = module_symbols
            .source_record(&source_file, source_files)
            .and_then(|record| record.canonical_os_path.as_ref())
        else {
            continue;
        };
        let Some(module_root) = resolver.module_root_for_file(canonical_path) else {
            continue;
        };

        let module_root_interned =
            intern_public_surface_path(&module_root, "Module root path", string_table, path_fork)?;
        let canonical_source = intern_public_surface_path(
            canonical_path,
            "Canonical source path",
            string_table,
            path_fork,
        )?;

        module_symbols
            .file_module_membership
            .insert(source_file, module_root_interned);
        module_symbols
            .file_module_membership
            .insert(canonical_source, module_root_interned);
    }

    Ok(())
}

fn build_module_root_boundaries(
    resolver: &ProjectPathResolver,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> PublicExportDataResult<Vec<ModuleRootBoundary>> {
    let mut module_root_boundaries = Vec::new();

    for module_root in resolver.module_roots() {
        let root_interned =
            intern_public_surface_path(module_root, "Module root path", string_table, path_fork)?;

        for surface in [ModuleRootRole::Normal, ModuleRootRole::Support] {
            let Some(root_file) =
                resolver.module_root_file_for_directory_surface(module_root, surface)
            else {
                continue;
            };
            let root_file = resolver.logical_path_for_canonical_file(&root_file)?;
            let root_file = intern_public_surface_path(
                &root_file,
                "Module root file logical path",
                string_table,
                path_fork,
            )?;

            if let Ok(relative) = module_root.strip_prefix(resolver.entry_root()) {
                let prefix_interned = intern_public_surface_path(
                    relative,
                    "Module root relative prefix path",
                    string_table,
                    path_fork,
                )?;
                module_root_boundaries.push(ModuleRootBoundary {
                    dependency_prefix: prefix_interned,
                    module_root: root_interned,
                    root_file,
                    surface,
                });
            }
        }
    }

    Ok(module_root_boundaries)
}

#[cfg(test)]
#[path = "tests/public_exports_tests.rs"]
mod tests;
