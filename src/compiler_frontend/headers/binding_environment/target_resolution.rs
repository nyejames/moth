//! Header-stage dependency target resolution.
//!
//! WHAT: resolves a parsed `@path/to/symbol` dependency into a concrete source symbol or external
//! package symbol.
//! WHY: keeping path-to-symbol resolution separate avoids duplicating the same exact-match,
//! suffix-match, and external-package lookup sequence across dependency callers.
//! MUST NOT: register visible names, enforce file-local collision policy, or validate export
//! flags (those belong in the orchestration layer and `visible_names.rs`).

use crate::compiler_frontend::compiler_messages::InvalidImportPathReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::imports;
use crate::compiler_frontend::external_packages::{
    ExternalPackageId, ExternalPackageRegistry, ExternalSymbolId,
};
use crate::compiler_frontend::headers::binding_environment::diagnostics;
use crate::compiler_frontend::headers::module_symbols::ModuleSymbols;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::projects::settings::{CONFIG_FILE_NAME, LANGUAGE_SOURCE_SUFFIX};
use rustc_hash::FxHashSet;

/// Resolved target of a single dependency path.
///
/// WHY: explicit enums make the resolution path visible in type names and match arms.
pub(crate) enum ResolvedDependencyTarget {
    Source {
        symbol_path: PathId,
        access: SourceDependencyAccess,
    },
    /// The requested file declares the name only as a receiver method, which is never bindable.
    /// Callers report a boundary the path crosses before they reject the method.
    ReceiverMethod {
        method_path: PathId,
    },
    External {
        symbol_id: ExternalSymbolId,
    },
}

/// Visibility surface that allowed a source dependency.
///
/// The selected public surface has already checked its exports. A direct file dependency still
/// needs the source-file export check.
#[derive(Clone, Debug)]
pub(crate) enum SourceDependencyAccess {
    Internal,
    DirectSourceExport,
    PublicExport,
}

/// Input bundle for resolving one dependency target.
///
/// WHY: avoids threading many state references as separate function parameters.
pub(crate) struct DependencyTargetResolutionInput<'a> {
    pub(crate) dependency_path: &'a PathId,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) module_symbols: &'a ModuleSymbols,
    pub(crate) external_package_registry: &'a ExternalPackageRegistry,
    pub(crate) string_table: &'a mut StringTable,
    pub(crate) path_fork: &'a PathInternerFork,
}

/// Result of resolving a dependency path against virtual external-package metadata.
///
/// WHY: direct external package dependencies need this lookup before source public export enforcement,
/// while ordinary source dependencies must continue through the public export path first.
pub(crate) enum ExternalPackageSymbolLookup {
    Found {
        symbol_id: ExternalSymbolId,
    },
    PackageFoundSymbolMissing {
        package_path: StringId,
        symbol_name: StringId,
        candidates: Vec<StringId>,
    },
    /// The authored path names a compiler-owned implicit package before any symbol lookup.
    ImplicitPackage,
    NoMatch,
}

/// Input bundle for external-package-only symbol lookup.
///
/// This deliberately does not include source files or source symbols, so callers cannot use it
/// to bypass source-backed package or module-root public export checks.
pub(crate) struct ExternalPackageSymbolResolutionInput<'a> {
    pub(crate) dependency_path: &'a PathId,
    pub(crate) external_package_registry: &'a ExternalPackageRegistry,
    pub(crate) string_table: &'a mut StringTable,
    pub(crate) path_fork: &'a PathInternerFork,
}

/// Resolve `@package/path/symbol` against virtual external package metadata only.
pub(crate) fn resolve_external_package_symbol(
    input: ExternalPackageSymbolResolutionInput<'_>,
) -> ExternalPackageSymbolLookup {
    match resolve_virtual_package_dependency(
        input.dependency_path,
        input.external_package_registry,
        input.string_table,
        input.path_fork,
    ) {
        VirtualPackageMatch::Found { symbol_id, .. } => {
            ExternalPackageSymbolLookup::Found { symbol_id }
        }
        VirtualPackageMatch::PackageFoundSymbolMissing {
            package_path,
            symbol_name,
            candidates,
        } => ExternalPackageSymbolLookup::PackageFoundSymbolMissing {
            package_path,
            symbol_name,
            candidates,
        },
        VirtualPackageMatch::ImplicitPackage => ExternalPackageSymbolLookup::ImplicitPackage,
        VirtualPackageMatch::NoMatch => ExternalPackageSymbolLookup::NoMatch,
    }
}

/// Resolve an `@path/to/symbol` to its concrete target.
///
/// WHAT: performs source-symbol resolution (exact match and suffix match with optional `.moth`
/// extension), file→symbol inference, and virtual-package lookup.
///
/// Returns `DirectSourceExport` for all source targets because this function does not know whether
/// the caller will later prove a more specific internal or public export access surface.
pub(crate) fn resolve_dependency_target(
    input: DependencyTargetResolutionInput<'_>,
) -> Result<ResolvedDependencyTarget, DiagnosticDraft> {
    if let Some(method_path) = resolve_receiver_method_target(&input)? {
        return Ok(ResolvedDependencyTarget::ReceiverMethod { method_path });
    }

    let module_file_paths = &input.module_symbols.module_file_paths;
    let bindable_symbol_paths = &input.module_symbols.dependency_bindable_source_symbol_paths;

    // Resolve as a source symbol dependency first.
    match resolve_dependency_target_path(
        input.dependency_path,
        bindable_symbol_paths,
        input.string_table,
        input.path_fork,
    ) {
        DependencyPathMatch::Resolved(symbol_path) => Ok(ResolvedDependencyTarget::Source {
            symbol_path,
            access: SourceDependencyAccess::DirectSourceExport,
        }),
        DependencyPathMatch::Ambiguous => Err(diagnostics::ambiguous_dependency_target(
            input.dependency_path,
            input.span,
        )),
        DependencyPathMatch::Missing => {
            // File→symbol inference: if the path matches a source file but not a symbol,
            // try appending the path's last component to the file path as the symbol name.
            if let DependencyPathMatch::Resolved(file_path) = resolve_dependency_target_path(
                input.dependency_path,
                module_file_paths,
                input.string_table,
                input.path_fork,
            ) && let Some(inferred_name) = input.path_fork.component(*input.dependency_path)
            {
                match resolve_inferred_dependency_target(
                    file_path,
                    inferred_name,
                    bindable_symbol_paths,
                    input.path_fork,
                ) {
                    DependencyPathMatch::Resolved(symbol_path) => {
                        return Ok(ResolvedDependencyTarget::Source {
                            symbol_path,
                            access: SourceDependencyAccess::DirectSourceExport,
                        });
                    }
                    DependencyPathMatch::Ambiguous => {
                        return Err(diagnostics::ambiguous_dependency_target(
                            input.dependency_path,
                            input.span,
                        ));
                    }
                    DependencyPathMatch::Missing => {
                        // The file exists but the inferred symbol does not. Fall through to
                        // standard error handling unless the file has a method of that name.
                        if let Some(method_path) = receiver_method_in_file(
                            input.module_symbols,
                            file_path,
                            inferred_name,
                            input.path_fork,
                        ) {
                            return Ok(ResolvedDependencyTarget::ReceiverMethod { method_path });
                        }
                    }
                }
            }

            // Try to resolve as a virtual package dependency.
            match resolve_external_package_symbol(ExternalPackageSymbolResolutionInput {
                dependency_path: input.dependency_path,
                external_package_registry: input.external_package_registry,
                string_table: input.string_table,
                path_fork: input.path_fork,
            }) {
                ExternalPackageSymbolLookup::Found { symbol_id } => {
                    return Ok(ResolvedDependencyTarget::External { symbol_id });
                }
                ExternalPackageSymbolLookup::ImplicitPackage => {
                    return Err(imports::invalid_import_path(
                        *input.dependency_path,
                        InvalidImportPathReason::ImplicitPackage,
                        input.span,
                    ));
                }
                ExternalPackageSymbolLookup::PackageFoundSymbolMissing {
                    package_path,
                    symbol_name,
                    candidates,
                } => {
                    return Err(diagnostics::missing_package_symbol(
                        symbol_name,
                        package_path,
                        candidates,
                        input.span,
                    ));
                }
                ExternalPackageSymbolLookup::NoMatch => {}
            }

            // If the path matches a module file but not a symbol, report a bare-file dependency error.
            if let DependencyPathMatch::Resolved(_) | DependencyPathMatch::Ambiguous =
                resolve_dependency_target_path(
                    input.dependency_path,
                    module_file_paths,
                    input.string_table,
                    input.path_fork,
                )
            {
                return Err(diagnostics::bare_file_dependency(
                    input.dependency_path,
                    input.span,
                ));
            }

            Err(diagnostics::missing_dependency_target(
                input.dependency_path,
                input.span,
            ))
        }
    }
}

/// Every receiver method with this name, paired with its declaring file.
fn receiver_methods_named<'a>(
    symbols: &'a ModuleSymbols,
    name: StringId,
    path_fork: &'a PathInternerFork,
) -> impl Iterator<Item = (PathId, PathId)> + 'a {
    symbols
        .receiver_method_paths
        .iter()
        .filter(move |method| path_fork.component(**method) == Some(name))
        .filter_map(move |method| {
            let file = symbols.canonical_source_by_symbol_path.get(method)?;
            Some((*method, *file))
        })
}

/// The first-interned method with this name in one file, so a diagnostic site is deterministic.
fn receiver_method_in_file(
    symbols: &ModuleSymbols,
    file: PathId,
    name: StringId,
    path_fork: &PathInternerFork,
) -> Option<PathId> {
    receiver_methods_named(symbols, name, path_fork)
        .filter(|(_, declaring_file)| *declaring_file == file)
        .map(|(method, _)| method)
        .min()
}

/// Find the method named by a path whose file declares that name only as a receiver method.
///
/// WHAT: picks the file among every file declaring that name, as a method or otherwise. An
///       ordinary declaration in the chosen file wins.
/// WHY: methods travel with their receiver type and are never import candidates. Matching only
///      ordinary declarations would let `@helper tick` skip a method in `helper.moth` and bind an
///      unrelated `tick` from `nested/helper.moth`.
fn resolve_receiver_method_target(
    input: &DependencyTargetResolutionInput<'_>,
) -> Result<Option<PathId>, DiagnosticDraft> {
    let symbols = input.module_symbols;
    let paths = input.path_fork;
    let Some(name) = paths.component(*input.dependency_path) else {
        return Ok(None);
    };
    let Some(requested_file) = paths
        .parent(*input.dependency_path)
        .filter(|file| paths.component(*file).is_some())
    else {
        return Ok(None);
    };

    let mut declaring_files: FxHashSet<PathId> = receiver_methods_named(symbols, name, paths)
        .map(|(_, file)| file)
        .collect();
    if declaring_files.is_empty() {
        return Ok(None);
    }
    let ordinary_files: FxHashSet<PathId> = symbols
        .dependency_bindable_source_symbol_paths
        .iter()
        .filter(|symbol| paths.component(**symbol) == Some(name))
        .filter_map(|symbol| paths.parent(*symbol))
        .collect();
    declaring_files.extend(&ordinary_files);

    match resolve_dependency_target_path(
        &requested_file,
        &declaring_files,
        input.string_table,
        paths,
    ) {
        DependencyPathMatch::Resolved(file) if !ordinary_files.contains(&file) => {
            Ok(receiver_method_in_file(symbols, file, name, paths))
        }
        DependencyPathMatch::Ambiguous => Err(diagnostics::ambiguous_dependency_target(
            input.dependency_path,
            input.span,
        )),
        DependencyPathMatch::Resolved(_) | DependencyPathMatch::Missing => Ok(None),
    }
}

/// Internal result of matching one dependency path against a candidate set.
enum DependencyPathMatch {
    Missing,
    Ambiguous,
    Resolved(PathId),
}

/// Match a requested path against a set of candidate paths.
///
/// WHAT: first tries an exact component match, then a suffix match. Both treat the `.moth`
/// extension as optional.
/// WHY: source syntax names `@path/to/symbol` while candidates keep their file names. Content files
/// declare nothing, so their extensions never match.
fn resolve_dependency_target_path(
    requested_path: &PathId,
    candidates: &FxHashSet<PathId>,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> DependencyPathMatch {
    let exact_matches: Vec<_> = candidates
        .iter()
        .filter(|candidate| {
            exact_path_matches_candidate(candidate, requested_path, string_table, path_fork)
        })
        .copied()
        .collect();

    match exact_matches.len() {
        1 => exact_matches
            .into_iter()
            .next()
            .map(DependencyPathMatch::Resolved)
            .unwrap_or(DependencyPathMatch::Missing),
        2.. => DependencyPathMatch::Ambiguous,
        _ => {
            let matches: Vec<_> = candidates
                .iter()
                .filter(|candidate| {
                    path_fork.ends_with(**candidate, *requested_path)
                        || suffix_matches_with_optional_source_extension(
                            candidate,
                            requested_path,
                            string_table,
                            path_fork,
                        )
                })
                .copied()
                .collect();
            match matches.len() {
                0 => DependencyPathMatch::Missing,
                1 => matches
                    .into_iter()
                    .next()
                    .map(DependencyPathMatch::Resolved)
                    .unwrap_or(DependencyPathMatch::Missing),
                _ => DependencyPathMatch::Ambiguous,
            }
        }
    }
}
fn resolve_inferred_dependency_target(
    file_path: PathId,
    inferred_name: StringId,
    candidates: &FxHashSet<PathId>,
    path_fork: &PathInternerFork,
) -> DependencyPathMatch {
    let mut found = None;
    for candidate in candidates {
        if path_fork.parent(*candidate) == Some(file_path)
            && path_fork.component(*candidate) == Some(inferred_name)
        {
            if found.is_some() {
                return DependencyPathMatch::Ambiguous;
            }
            found = Some(*candidate);
        }
    }
    found
        .map(DependencyPathMatch::Resolved)
        .unwrap_or(DependencyPathMatch::Missing)
}

/// Result of attempting to resolve a dependency path as a virtual package symbol.
enum VirtualPackageMatch {
    Found {
        symbol_id: ExternalSymbolId,
    },
    PackageFoundSymbolMissing {
        package_path: StringId,
        symbol_name: StringId,
        candidates: Vec<StringId>,
    },
    /// The authored path names a compiler-owned implicit package before any symbol lookup.
    ImplicitPackage,
    NoMatch,
}

/// Attempts to resolve a dependency path as a virtual package symbol.
///
/// WHAT: checks whether the dependency path matches `package/path/symbol` where `package/path`
/// is a known virtual package in the builder-provided registry.
/// WHY: virtual package dependencies share the same `@`-prefixed path syntax as file dependencies,
/// so they are distinguished at resolution time rather than tokenization time.
fn resolve_virtual_package_dependency(
    requested_path: &PathId,
    registry: &ExternalPackageRegistry,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> VirtualPackageMatch {
    let Some(package_match) =
        registry.longest_package_prefix_for_dependency(*requested_path, path_fork, string_table)
    else {
        return VirtualPackageMatch::NoMatch;
    };
    // Source-binding policy is a property of the matched package, so it applies before any
    // symbol lookup. A misspelled member must not reach candidate suggestions that name
    // compiler-owned helpers the author cannot import.
    if !registry.package_is_source_bindable(&package_match.package_path) {
        return VirtualPackageMatch::ImplicitPackage;
    }
    let package_path = string_table.intern(&package_match.package_path);

    let mut components = Vec::new();
    let requested_components = path_fork.resolve_components(*requested_path, &mut components);
    let symbol_components = &requested_components[package_match.matched_component_count..];
    let symbol_name = symbol_components
        .last()
        .copied()
        .unwrap_or_else(|| string_table.intern("<unknown>"));

    if symbol_components.len() != 1 {
        // Multi-component symbol paths within packages are not supported yet.
        return VirtualPackageMatch::PackageFoundSymbolMissing {
            package_path,
            symbol_name,
            candidates: Vec::new(),
        };
    }

    let symbol_name_str = string_table.resolve(symbol_name);
    if let Some(symbol_id) =
        registry.resolve_package_symbol(&package_match.package_path, symbol_name_str)
    {
        return VirtualPackageMatch::Found { symbol_id };
    }

    // Package exists but symbol doesn't — stop searching shorter prefixes
    // so we report the missing symbol accurately.
    VirtualPackageMatch::PackageFoundSymbolMissing {
        package_path,
        symbol_name,
        candidates: one_component_export_candidates(
            registry,
            package_match.package_id,
            string_table,
        ),
    }
}

fn one_component_export_candidates(
    registry: &ExternalPackageRegistry,
    package_id: ExternalPackageId,
    string_table: &mut StringTable,
) -> Vec<StringId> {
    let Some(package) = registry.get_package_by_id(package_id) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for path in package
        .function_ids
        .keys()
        .chain(package.type_ids.keys())
        .chain(package.constant_ids.keys())
    {
        if path.is_single() {
            names.push(string_table.intern(path.leaf()));
        }
    }
    names
}

fn exact_path_matches_candidate(
    candidate: &PathId,
    requested: &PathId,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> bool {
    let mut candidate_components = Vec::new();
    let mut requested_components = Vec::new();
    source_components_match(
        path_fork.resolve_components(*candidate, &mut candidate_components),
        path_fork.resolve_components(*requested, &mut requested_components),
        string_table,
    )
}

pub(super) fn suffix_matches_with_optional_source_extension(
    candidate: &PathId,
    requested: &PathId,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> bool {
    if path_fork.depth(*requested) > path_fork.depth(*candidate) {
        return false;
    }
    let mut candidate_components = Vec::new();
    let mut requested_components = Vec::new();
    let candidate_components = path_fork.resolve_components(*candidate, &mut candidate_components);
    let requested_components = path_fork.resolve_components(*requested, &mut requested_components);
    let start_index = candidate_components.len() - requested_components.len();
    source_components_match(
        &candidate_components[start_index..],
        requested_components,
        string_table,
    )
}

fn source_components_match(
    candidate: &[StringId],
    requested: &[StringId],
    string_table: &StringTable,
) -> bool {
    if candidate.len() != requested.len() {
        return false;
    }

    candidate
        .iter()
        .zip(requested)
        .all(|(&candidate, &requested)| {
            if candidate == requested {
                return true;
            }
            let candidate = string_table.resolve(candidate);
            let requested = string_table.resolve(requested);
            // A config-named directory needs its full spelling; it is not a source file stem.
            candidate != CONFIG_FILE_NAME
                && requested != CONFIG_FILE_NAME
                && (candidate.strip_suffix(LANGUAGE_SOURCE_SUFFIX) == Some(requested)
                    || requested.strip_suffix(LANGUAGE_SOURCE_SUFFIX) == Some(candidate))
        })
}

// --------------------------
//  Namespace dependency resolution
// --------------------------

/// Resolved target of a namespace dependency (`@path` without direct selections).
///
/// WHAT: a namespace dependency resolves to either a source file surface or an external package
/// surface, producing a shallow field-access-only record in the depending file.
pub(crate) enum ResolvedNamespaceTarget {
    SourceFile {
        path: PathId,
        route: Option<ResolvedNamespaceRoute>,
    },
    ExternalPackage {
        package_path: StringId,
    },
}

#[derive(Clone, Copy)]
pub(crate) struct ResolvedNamespaceRoute {
    /// Exact route on the publishing facade.
    pub(super) route: PathId,
    /// Full module-relative key shared with direct selections of the same member.
    pub(super) provider: PathId,
}

/// Input bundle for resolving one namespace dependency target.
pub(crate) struct NamespaceTargetResolutionInput<'a> {
    pub(crate) dependency_path: &'a PathId,
    pub(crate) source_lookup_path: &'a PathId,
    pub(crate) module_file_paths: &'a FxHashSet<PathId>,
    pub(crate) external_package_registry: &'a ExternalPackageRegistry,
    pub(crate) string_table: &'a mut StringTable,
    pub(crate) path_fork: &'a PathInternerFork,
}

/// Resolve a bare `@path` dependency to its namespace target.
///
/// WHAT: first checks whether the path matches a known source file (with optional `.moth`
/// extension), then checks whether it matches a known external package exactly.
/// WHY: namespace dependencies create field-access-only records; they must resolve to a concrete
/// file or package surface, not to individual symbols.
pub(crate) fn resolve_namespace_target(
    input: NamespaceTargetResolutionInput<'_>,
) -> Option<ResolvedNamespaceTarget> {
    // 1. Try to match as a source file path.
    let file_match = resolve_dependency_target_path(
        input.source_lookup_path,
        input.module_file_paths,
        input.string_table,
        input.path_fork,
    );

    if let DependencyPathMatch::Resolved(file_path) = file_match {
        return Some(ResolvedNamespaceTarget::SourceFile {
            path: file_path,
            route: None,
        });
    }

    // 2. Try to match as an external package (exact path only).
    if let Some(package_match) = input
        .external_package_registry
        .longest_package_prefix_for_dependency(
            *input.dependency_path,
            input.path_fork,
            input.string_table,
        )
        && package_match.matched_component_count
            == input.path_fork.depth(*input.dependency_path) as usize
    {
        let package_path = input.string_table.intern(&package_match.package_path);
        return Some(ResolvedNamespaceTarget::ExternalPackage { package_path });
    }

    None
}
