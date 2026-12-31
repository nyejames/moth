//! Pre-AST direct-export identity seed for the directly-defined public surface.
//!
//! WHAT: owns the one construction path that turns already-bound, sorted declaration shells and
//!       the header-built public export metadata into the transient [`DirectExportSeed`] at the
//!       semantic compilation boundary. The seed carries the validated module origin, free-namespace
//!       [`ExportBinding`] values, binding exports, diagnostic provenance and the transient public
//!       declaration origins keyed by their exact local paths. Provider re-exports carry only
//!       their stable origins; they have no local declaration path to project.
//! WHY: the compiler design overview requires public-interface facts to be built once from
//!      retained header facts at the semantic boundary, never by reparsing source or scanning
//!      HIR/AST/backend output. Keeping this construction in one narrow compiler-semantic module
//!      keeps stage ownership clear: the headers own declaration-shell discovery, this module
//!      owns stable export-origin projection, and the declaration-record projection in
//!      `direct_projection` owns the final public semantics.
//!
//! ## Pre-AST projection
//!
//! Free export bindings and their local declaration origins are projected from bound, sorted
//! header shells before AST construction ([`build_direct_export_seed`]). The post-AST join
//! uses those origins and the exact resolved paths to project type roots and receiver methods.
//!
//! The seed is destructured and consumed by [`PublicInterfaceDraftBuilder`](super::direct_projection::PublicInterfaceDraftBuilder):
//! the module origin and export bindings move into the [`PublicInterfaceDraft`](super::model::PublicInterfaceDraft)
//! and the local declaration origin index is dropped before the draft boundary.
//!
//! ## Scope
//!
//! Only declarations defined directly in the active module root's public surface are recorded
//! as directly-defined exports: free functions, nominal structs, choices, transparent aliases,
//! constants and traits. Receiver methods are attached to their exported receiver type's surface
//! rather than becoming free namespace bindings. Same-module re-exports from the root's public
//! export surface that target private-file declarations are joined alongside directly-defined
//! exports.
//! Cross-module re-exports from provider interfaces are joined during recursive closure at
//! publication time.
//!
//! The declaration-kind set recorded here matches the directly-defined public export surface
//! owned by `headers::public_exports` and `ast::module_ast::environment::public_surface`. Those
//! owners keep their own stage-local predicates because their file-role semantics differ
//! (export-capable roots versus the active module root alone); this module's projection is
//! narrower because imported-module-root headers belong to another module's component.

use super::SourceProviderDependencySet;
use super::model::{PublicBindingExport, PublicExportDiagnosticProvenance};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, DiagnosticDraft, InvalidDeclarationReason,
};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::module_symbols::{
    ModuleSymbols, PublicExportEntry, PublicExportTarget,
};
use crate::compiler_frontend::headers::parse_file_headers::{Header, HeaderKind};
use crate::compiler_frontend::semantic_identity::{
    ExportBinding, OriginConstantId, OriginDeclarationId, OriginFunctionId, OriginTraitId,
    OriginTypeCategory, OriginTypeId, PublicExportRoute, StableModuleOriginIdentity,
};
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::source_module_origin::SourceModuleOriginTable;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

use rustc_hash::{FxHashMap, FxHashSet};

/// Pre-AST seed of the directly-defined public export identity facts.
///
/// The local origin index is scoped to declarations published by this facade. It lets later
/// projection join resolved roots and receiver paths without deriving identity from a leaf name.
#[derive(Debug, PartialEq)]
pub(crate) struct DirectExportSeed {
    module_origin: StableModuleOriginIdentity,
    export_bindings: Vec<ExportBinding>,
    export_diagnostic_provenance: Vec<PublicExportDiagnosticProvenance>,
    binding_exports: Vec<PublicBindingExport>,
    local_origins: FxHashMap<PathId, OriginDeclarationId>,
}
pub(crate) struct DirectExportSeedParts {
    pub(crate) module_origin: StableModuleOriginIdentity,
    pub(crate) export_bindings: Vec<ExportBinding>,
    pub(crate) export_diagnostic_provenance: Vec<PublicExportDiagnosticProvenance>,
    pub(crate) binding_exports: Vec<PublicBindingExport>,
}

impl DirectExportSeed {
    /// Test fixture constructor for already-ordered bindings and their exact local origins.
    #[cfg(test)]
    pub(crate) fn new(
        module_origin: StableModuleOriginIdentity,
        export_bindings: Vec<ExportBinding>,
        local_origins: FxHashMap<PathId, OriginDeclarationId>,
    ) -> Self {
        Self {
            module_origin,
            export_bindings,
            export_diagnostic_provenance: Vec::new(),
            binding_exports: Vec::new(),
            local_origins,
        }
    }

    /// The stable origin of the module that owns these directly defined exports.
    pub(crate) fn module_origin(&self) -> &StableModuleOriginIdentity {
        &self.module_origin
    }

    /// The free-namespace export bindings for directly defined public declarations, in
    /// deterministic order. Excludes receiver methods.
    pub(crate) fn export_bindings(&self) -> &[ExportBinding] {
        &self.export_bindings
    }

    /// Authored source provenance for directly-defined public export spellings, in deterministic
    /// public-name order. This is diagnostic metadata, not part of semantic export identity.
    #[cfg(test)]
    pub(crate) fn export_diagnostic_provenance(&self) -> &[PublicExportDiagnosticProvenance] {
        &self.export_diagnostic_provenance
    }

    pub(crate) fn local_origins(&self) -> &FxHashMap<PathId, OriginDeclarationId> {
        &self.local_origins
    }

    /// Move the stable exports into the draft, dropping their transient local paths.
    pub(crate) fn into_parts(self) -> DirectExportSeedParts {
        let Self {
            module_origin,
            export_bindings,
            export_diagnostic_provenance,
            binding_exports,
            local_origins: _,
        } = self;

        DirectExportSeedParts {
            module_origin,
            export_bindings,
            export_diagnostic_provenance,
            binding_exports,
        }
    }
}

/// Check the defining declarations before either facade publishes a constant by stable origin.
///
/// Normal and support may both select the same helper. Only the local declaration path
/// distinguishes that case from two helpers defining the same name. Walk headers in stable
/// order within each facade rather than choosing a diagnostic from hash iteration order.
pub(in crate::compiler_frontend) fn validate_public_constant_origins<'a>(
    facades: impl Iterator<Item = &'a DirectExportSeed>,
    headers: &[Header],
    paths: &PathInternerFork,
) -> Result<(), DiagnosticDraft> {
    let mut declarations = FxHashMap::default();
    for facade in facades {
        if facade.local_origins.is_empty() {
            continue;
        }
        for header in headers {
            if !matches!(header.kind, HeaderKind::Constant { .. }) {
                continue;
            }
            let path = header.declaration_path;
            let Some(OriginDeclarationId::Constant(origin)) = facade.local_origins.get(&path)
            else {
                continue;
            };
            if let Some((previous, site)) = declarations.insert(origin, (path, header.name_span))
                && previous != path
            {
                return Err(names_declarations::invalid_declaration(
                    InvalidDeclarationReason::DuplicatePublicConstantOrigin,
                    paths.component(path),
                    header.name_span,
                )
                .with_label(site, Some(LabelDraftMessage::PreviousDeclaration)));
            }
        }
    }
    Ok(())
}

/// Build the pre-AST seed of the directly-defined public export identity facts.
///
/// WHAT: projects the sorted declaration shells and header-built public export metadata into free
///       export bindings and the exact local declaration origin index. The active root's owning
///       stable module origin is resolved from the per-file `SourceModuleOriginTable` using the
///       retained active root `SourceId`, not from a loose module-origin argument. It reads no
///       source text, tokens, HIR, AST or backend output. The caller retains the seed
///       only on overall semantic success; a diagnosed module exposes no seed.
/// WHY: the semantic compilation boundary already holds the bound, sorted declaration shells and
///      the public export metadata, so stable export origins are projected here once rather than
///      reconstructed by a later stage. Resolving the origin from the table validates that every
///      directly-defined public declaration belongs to one unique active module origin, instead
///      of trusting a single loose argument.
#[allow(
    clippy::too_many_arguments,
    reason = "export seed projection keeps the origin table, active root id, sorted headers, symbols, provider dependencies, registry, and string/path state as separate borrows"
)]
pub(in crate::compiler_frontend) fn build_direct_export_seed(
    source_module_origins: &SourceModuleOriginTable,
    active_root_file_id: SourceId,
    sorted_headers: &[Header],
    module_symbols: &ModuleSymbols,
    source_provider_dependencies: &SourceProviderDependencySet<'_>,
    external_registry: &ExternalPackageRegistry,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Result<DirectExportSeed, InfrastructureFailure> {
    let active_origin =
        resolve_active_module_origin(source_module_origins, active_root_file_id, sorted_headers)?;
    let FreeExports {
        export_bindings,
        export_diagnostic_provenance,
        local_origins,
    } = collect_free_export_bindings(
        source_module_origins,
        &active_origin,
        active_root_file_id,
        sorted_headers,
        module_symbols,
        source_provider_dependencies,
        string_table,
        path_fork,
    )?;
    let binding_exports = collect_binding_exports(
        &active_origin,
        active_root_file_id,
        module_symbols,
        source_provider_dependencies,
        external_registry,
        string_table,
        path_fork,
    )?;

    Ok(DirectExportSeed {
        module_origin: active_origin,
        export_bindings,
        export_diagnostic_provenance,
        binding_exports,
        local_origins,
    })
}

fn collect_binding_exports<'a>(
    module_origin: &StableModuleOriginIdentity,
    active_root_file_id: SourceId,
    module_symbols: &ModuleSymbols,
    source_provider_dependencies: &'a SourceProviderDependencySet<'a>,
    external_registry: &ExternalPackageRegistry,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Result<Vec<PublicBindingExport>, InfrastructureFailure> {
    // Synthetic single-file compilation does not construct a Stage 0 module namespace and never
    // publishes a provider interface. Binding-backed re-exports belong to canonical graph jobs,
    // whose prepared symbols always carry module-root membership.
    if module_symbols.file_module_membership.is_empty() {
        return Ok(Vec::new());
    }

    let has_direct_binding_export = module_symbols
        .module_root_public_exports
        .values()
        .chain(module_symbols.source_package_public_exports.values())
        .flatten()
        .any(|entry| matches!(entry.target, PublicExportTarget::External(_)));
    if !has_direct_binding_export && source_provider_dependencies.is_empty() {
        return Ok(Vec::new());
    }

    let Some(active_root_source) = module_symbols
        .source_paths_by_source_id
        .get(&active_root_file_id)
    else {
        return Ok(Vec::new());
    };
    let mut entries = Vec::new();

    if let Some(root_entries) = module_symbols
        .module_root_public_exports
        .get(active_root_source)
    {
        entries.extend(root_entries);
    }
    if let Some(package_prefix) = module_symbols
        .file_package_membership
        .get(active_root_source)
        && let Some(package_entries) = module_symbols
            .source_package_public_exports
            .get(package_prefix)
    {
        entries.extend(package_entries);
    }

    let mut exports = Vec::new();
    for entry in entries {
        let target = match &entry.target {
            PublicExportTarget::External(symbol_id) => external_registry
                .canonical_symbol_identity(*symbol_id)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                        "binding re-export construction: external symbol {:?} has no canonical package identity",
                        symbol_id
                    ))
                })?,
            PublicExportTarget::ProviderSelection {
                selection: dependency_selection,
                source_name: selected_name,
                ..
            } => {
                let resolved_clause = source_provider_dependencies
                    .resolve_clause(dependency_selection.shell)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                            "binding re-export construction: provider selection {:?} has no resolved provider",
                            dependency_selection
                        ))
                    })?;
                let selected_name_text = string_table.resolve(*selected_name);
                let view = source_provider_dependencies.binding_view(resolved_clause.provider)?;
                let Some(binding) = view
                    .binding_export(resolved_clause.route, selected_name_text)
                else {
                    // Source-backed provider exports are projected by the ordinary re-export
                    // path below; this collector owns only binding-backed public exports.
                    continue;
                };
                binding.target.clone()
            }
            PublicExportTarget::SourceDeclaration { .. } => continue,
        };

        exports.push(PublicBindingExport {
            exporting_module: module_origin.clone(),
            route: stable_public_export_route(entry.route, path_fork, string_table),
            public_name: string_table.resolve(entry.export_name).to_owned(),
            target,
        });
    }

    exports.sort_by(|left, right| {
        left.route
            .cmp(&right.route)
            .then_with(|| left.public_name.cmp(&right.public_name))
    });
    exports.dedup_by(|left, right| left == right);
    for pair in exports.windows(2) {
        if pair[0].route == pair[1].route && pair[0].public_name == pair[1].public_name {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "binding re-export construction: duplicate public export '{}' in route '{}' in module {:?}",
                    pair[0].public_name,
                    pair[0].route.as_str(),
                    module_origin
                ),
            ));
        }
    }
    Ok(exports)
}

/// Resolve the one active module origin from the per-file source-origin table.
///
/// WHAT: resolves the active root's owning origin by looking up `active_root_file_id` in the
///       `SourceModuleOriginTable`. The active root must have an owning project-module origin;
///       an unowned active root is an internal failure, not a fallback to a loose argument. This
///       validation runs even when the module has zero directly-defined public exports, so the
///       empty seed still carries a validated active origin. Every directly-defined public
///       header must carry a retained `file_id` and its table origin must equal the active root
///       origin, catching any header that does not belong to the active module root.
/// WHY: the projection must not trust a loose module-origin argument. The table makes the owning
///      origin a per-file fact derived from the graph, so the projection validates the active
///      root's origin instead of assuming it. Removing the canonical-path fallback ensures every
///      declaration identity enters through the same retained file identity, not a path-derived
///      guess.
fn resolve_active_module_origin(
    source_module_origins: &SourceModuleOriginTable,
    active_root_file_id: SourceId,
    sorted_headers: &[Header],
) -> Result<StableModuleOriginIdentity, InfrastructureFailure> {
    let active_origin = source_module_origins
        .origin_for(active_root_file_id)?
        .ok_or_else(|| {
            InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                "defined public export-origin construction: the active root (file id {}) has no owning module origin in the source module origin table",
                active_root_file_id.index()
            ))
        })?
        .clone();

    for header in sorted_headers {
        if !is_directly_defined_public_export(header)
            || header.tokens.source() != active_root_file_id
        {
            continue;
        }

        let file_id = header.tokens.source();

        let header_origin = source_module_origins
            .origin_for(file_id)?
            .ok_or_else(|| {
            InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                "defined public export-origin construction: a directly-defined public header's source file (file id {}) has no owning module origin",
                file_id.index()
            ))
        })?;

        if header_origin != &active_origin {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "defined public export-origin construction: a directly-defined public header's owning module origin ({:?}) does not match the active root origin ({:?})",
                    header_origin, active_origin
                ),
            ));
        }
    }

    Ok(active_origin)
}

/// Build the transient stable public source-nominal origin index for the type-surface projection.
///
/// WHAT: maps canonical declaration paths to stable [`OriginTypeId`] values for every
///       `Struct`/`Choice` declaration whose canonical source path is targeted by at least one
///       retained module-root or source-package public export entry, deriving each origin from
///       the header's retained [`SourceId`] through the [`SourceModuleOriginTable`]. This mirrors
///       the AST `source_path_is_public_from_root_file` nameability owner: a nominal is public/
///       nameable when a retained public export entry targets its source path. That single rule
///       covers directly-defined active-root public nominal roots, imported project-graph public
///       nominal roots (each targeted by its own module root's public export entry) and
///       privately-authored nominals exposed through a public alias or re-export (a normal-file
///       declaration targeted by a module-root public export entry). It excludes private
///       nominal declarations with no public export target. Active-root nominals resolve to the
///       active module origin; imported project-graph nominals resolve to their defining provider
///       module origin, so a directly-defined public signature or field that references an
///       imported public nominal projects to `SourceNominal(provider_origin)` rather than the
///       active module origin. Source-package headers outside the project-module graph are
///       deliberately absent from the index because their nominals are not project-graph-owned,
///       and a projected public type that requires one fails through the total nominal resolver
///       with a precise `InfrastructureFailure`.
///
/// WHY: canonical type projection must also resolve references outside the facade's own
///      declaration roots, so this expanded index is built from the already-sorted retained headers,
///      the header-built public export maps and the per-file origin table without re-scanning
///      source. It never invents a second visibility rule from `FileRole` and `export_mode` alone:
///      the public export targeting fact already retained by `headers::public_exports` is the
///      single authority. It is transient: it exists only to feed the projection and is not
///      retained on the seed.
///
/// Rejects an out-of-range table lookup, a duplicate canonical nominal path,
/// a category inconsistency or a conflicting origin explicitly. It never silently overwrites an
/// existing entry.
pub(in crate::compiler_frontend) fn build_public_source_nominal_origin_index(
    source_module_origins: &SourceModuleOriginTable,
    sorted_headers: &[Header],
    module_symbols: &ModuleSymbols,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Result<FxHashMap<PathId, OriginTypeId>, InfrastructureFailure> {
    let mut origins: FxHashMap<PathId, OriginTypeId> = FxHashMap::default();

    for header in sorted_headers {
        if !is_public_export_targeted_nominal_declaration(header, module_symbols) {
            continue;
        }

        // A public export-targeted declaration always carries a defining name recorded by the
        // header parser. A missing name is an impossible metadata gap, not a silent exclusion.
        let Some(name) = path_name(header.declaration_path, path_fork, string_table) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "defined public export-origin construction: a public export-targeted nominal type header has no resolvable defining name (path: {:?})",
                    header.declaration_path
                ),
            ));
        };

        let category = match &header.kind {
            HeaderKind::Custom { .. } => OriginTypeCategory::Custom,
            _ => continue,
        };

        let file_id = header.tokens.source();

        let Some(module_origin) = source_module_origins.origin_for(file_id)? else {
            continue;
        };

        let origin = OriginTypeId::new(module_origin.clone(), name.to_owned(), category);

        if let Some(existing) = origins.get(&header.declaration_path) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "defined public export-origin construction: a duplicate canonical nominal path resolves to conflicting origins (path: {:?}; existing {:?}, new {:?})",
                    header.declaration_path, existing, origin
                ),
            ));
        }
        origins.insert(header.declaration_path, origin);
    }

    Ok(origins)
}

/// Build the transient stable public source-trait origin index for bound projection.
///
/// WHAT: maps each directly-defined, imported project-graph or public-alias-target trait
///       declaration's canonical path to a stable `OriginTraitId`, so a bound that references an
///       imported or alias-target project-graph trait resolves to that trait's defining provider
///       module origin rather than the active module origin. Source-package headers outside the
///       project-module graph are deliberately absent from the index because their traits are not
///       project-graph-owned. A bound that requires such an imported trait still
///       projects: `ResolvedTraitSourceFact::classify` reads its registered `Source` identity
///       before this index is consulted.
///
/// Reuses the shared [`PublicExportTarget::is_source_path`] authority via
/// [`any_retained_public_export_targets_source_path`] so trait origin indexing and nominal
/// origin indexing cannot drift on what a public export targets. It never uses display/path
/// identity fallback.
///
/// Rejects an out-of-range table lookup, a duplicate canonical trait path
/// or a conflicting origin explicitly. It never silently overwrites an existing entry.
pub(in crate::compiler_frontend) fn build_public_source_trait_origin_index(
    source_module_origins: &SourceModuleOriginTable,
    sorted_headers: &[Header],
    module_symbols: &ModuleSymbols,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Result<FxHashMap<PathId, OriginTraitId>, InfrastructureFailure> {
    let mut origins: FxHashMap<PathId, OriginTraitId> = FxHashMap::default();

    for header in sorted_headers {
        if !is_public_export_targeted_trait_declaration(header, module_symbols) {
            continue;
        }
        let Some(name) = path_name(header.declaration_path, path_fork, string_table) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "defined public export-origin construction: a public export-targeted trait header has no resolvable defining name (path: {:?})",
                    header.declaration_path
                ),
            ));
        };

        let file_id = header.tokens.source();

        let Some(module_origin) = source_module_origins.origin_for(file_id)? else {
            continue;
        };

        let origin = OriginTraitId::new(module_origin.clone(), name.to_owned());

        if let Some(existing) = origins.get(&header.declaration_path) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "defined public export-origin construction: a duplicate canonical trait path resolves to conflicting origins (path: {:?}; existing {:?}, new {:?})",
                    header.declaration_path, existing, origin
                ),
            ));
        }
        origins.insert(header.declaration_path, origin);
    }

    Ok(origins)
}

/// Whether a header is a nominal-type declaration whose canonical source path is targeted by a
/// retained public export entry.
///
/// WHAT: admits a `Struct`/`Choice` declaration when at least one retained module-root or
///       source-package public export entry targets its canonical source path. This mirrors the
///       AST `source_path_is_public_from_root_file` nameability owner using the shared
///       [`PublicExportTarget::is_source_path`] predicate, so origin indexing and nameability
///       cannot drift on what a public export targets. Unlike
///       [`is_directly_defined_public_export`] this does not gate on `FileRole` or `export_mode`:
///       a normal-file declaration with no public export of its own is admitted when a module-root
///       public alias or re-export targets it, and an imported module-root public nominal is
///       admitted because its own module root's public export entry targets it.
fn is_public_export_targeted_nominal_declaration(
    header: &Header,
    module_symbols: &ModuleSymbols,
) -> bool {
    matches!(&header.kind, HeaderKind::Custom { .. })
        && any_retained_public_export_targets_source_path(module_symbols, header.declaration_path)
}

/// Whether a header is a trait declaration whose canonical source path is targeted by a
/// retained public export entry.
///
/// WHAT: admits a `Trait` declaration when at least one retained module-root or source-package
///       public export entry targets its canonical source path. This mirrors the nominal
///       origin index using the shared [`PublicExportTarget::is_source_path`] predicate, so
///       trait origin indexing and nameability cannot drift on what a public export targets.
fn is_public_export_targeted_trait_declaration(
    header: &Header,
    module_symbols: &ModuleSymbols,
) -> bool {
    matches!(&header.kind, HeaderKind::Trait { .. })
        && any_retained_public_export_targets_source_path(module_symbols, header.declaration_path)
}

/// Whether any retained module-root or source-package public export entry targets the given
/// source declaration path.
///
/// WHAT: membership-only scan over the header-built public export maps. Both maps are retained
///       header facts, so this is a header-owned query, not AST nameability policy: the AST owner
///       keeps its per-root-file scoping and builtin visibility, and this index uses the same
///       shared [`PublicExportTarget::is_source_path`] predicate for the entry-target match.
fn any_retained_public_export_targets_source_path(
    module_symbols: &ModuleSymbols,
    path: PathId,
) -> bool {
    module_symbols
        .module_root_public_exports
        .values()
        .any(|entries| {
            entries
                .iter()
                .any(|entry| entry.target.is_source_path(&path))
        })
        || module_symbols
            .source_package_public_exports
            .values()
            .any(|entries| {
                entries
                    .iter()
                    .any(|entry| entry.target.is_source_path(&path))
            })
}

struct FreeExports {
    export_bindings: Vec<ExportBinding>,
    export_diagnostic_provenance: Vec<PublicExportDiagnosticProvenance>,
    local_origins: FxHashMap<PathId, OriginDeclarationId>,
}

/// Collect the free-namespace export bindings for directly-defined public declarations and
/// re-exported same-module declarations.
///
/// Receiver methods are excluded here: they are attached to their receiver through the
/// callable seed table (see `build_callable_seed_table`) and must not become independent
/// free namespace bindings.
///
/// Re-exports from the root's public export surface that target same-module private-file
/// declarations are joined here alongside directly-defined root-file exports. Each re-export's public name
/// comes from the `module_root_public_exports` entry and its origin is derived from the target
/// declaration's header through the `SourceModuleOriginTable`.
#[allow(
    clippy::too_many_arguments,
    reason = "export projection keeps origins, module identity, active root, sorted headers, symbols, provider context and identity tables separate"
)]
fn collect_free_export_bindings(
    source_module_origins: &SourceModuleOriginTable,
    module_origin: &StableModuleOriginIdentity,
    active_root_file_id: SourceId,
    sorted_headers: &[Header],
    module_symbols: &ModuleSymbols,
    source_provider_dependencies: &SourceProviderDependencySet<'_>,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Result<FreeExports, InfrastructureFailure> {
    let mut export_bindings = Vec::new();
    let mut export_diagnostic_provenance = Vec::new();
    let mut local_origins = FxHashMap::default();
    let mut seen_public_names: FxHashSet<(PublicExportRoute, String)> = FxHashSet::default();
    let mut directly_projected_exports: FxHashSet<(Option<PathId>, StringId)> =
        FxHashSet::default();

    for header in sorted_headers {
        if !is_directly_defined_public_export(header)
            || header.tokens.source() != active_root_file_id
        {
            continue;
        }

        // A directly-defined public authored declaration always has a defining name. A missing
        // name is an impossible metadata gap that must not silently omit a public export from the
        // seed.
        let Some(name_id) = path_fork.component(header.declaration_path) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "defined public export-origin construction: a directly-defined public declaration header has no resolvable defining name (path: {:?})",
                    header.declaration_path
                ),
            ));
        };
        let name = string_table.resolve(name_id);

        let Some(origin) =
            free_export_declaration_origin(header, module_origin, module_symbols, name)
        else {
            // The only public declaration that returns `None` after the public check passed is a
            // receiver method, which travels with its receiver surface instead of the free
            // namespace. That exclusion is intentional.
            continue;
        };
        local_origins.insert(header.declaration_path, origin.clone());
        let route_path = header.export_mode.route().map(|route| route.path);
        directly_projected_exports.insert((route_path, name_id));
        let route = stable_public_export_route(route_path, path_fork, string_table);
        seen_public_names.insert((route.clone(), name.to_owned()));
        let public_name = name.to_owned();
        export_bindings.push(ExportBinding::new(
            module_origin.clone(),
            route.clone(),
            public_name.clone(),
            origin,
        ));
        export_diagnostic_provenance.push(PublicExportDiagnosticProvenance {
            route,
            public_name,
            span: header.name_span,
        });
    }

    // Collect re-export bindings from the module root's public export entries. These entries
    // cover declarations from private files re-exported through the root's public export
    // surface.
    // Directly-defined exports were already projected above. Skip them by their raw
    // `(route, leaf)` key before re-export projection builds an owned route and binding.
    let reexport_bindings = collect_reexport_bindings(
        source_module_origins,
        module_origin,
        active_root_file_id,
        sorted_headers,
        module_symbols,
        source_provider_dependencies,
        &directly_projected_exports,
        string_table,
        path_fork,
    )?;
    for reexport in reexport_bindings {
        let route = reexport.binding.route().clone();
        let public_name = reexport.binding.public_name().to_owned();
        if seen_public_names.insert((route.clone(), public_name.clone())) {
            if let Some(path) = reexport.local_path {
                local_origins
                    .entry(path)
                    .or_insert_with(|| reexport.binding.origin().clone());
            }
            export_bindings.push(reexport.binding);
            export_diagnostic_provenance.push(PublicExportDiagnosticProvenance {
                route,
                public_name,
                span: reexport.provenance,
            });
        }
    }

    // Deterministic order independent of hash-map iteration and declaration scheduling: sort by
    // route and public name, then by declaration category so two bindings can never tie
    // ambiguously.
    export_bindings.sort_by(|left, right| {
        left.route()
            .cmp(right.route())
            .then_with(|| left.public_name().cmp(right.public_name()))
            .then_with(|| {
                declaration_category_rank(left.origin())
                    .cmp(&declaration_category_rank(right.origin()))
            })
    });

    export_diagnostic_provenance.sort_by(|left, right| {
        left.route
            .cmp(&right.route)
            .then_with(|| left.public_name.cmp(&right.public_name))
    });
    Ok(FreeExports {
        export_bindings,
        export_diagnostic_provenance,
        local_origins,
    })
}

/// Collect source and provider re-export bindings from `module_root_public_exports`.
///
/// WHAT: iterates the header-built public export map for the active module root, including
///       entries from `@package.moth`. Each `PublicExportTarget::SourceDeclaration` whose target path belongs
///       to the active module is resolved to an `ExportBinding` with the export name and the
///       declaration's stable origin. `External` targets are deferred to the binding-backed
///       re-export owner. Provider selections preserve donor origins; interface closure later
///       imports the referenced facts.
/// WHY: the public export surface may re-export declarations from private files within the same module.
/// Those declarations are not in the active root file, so `is_directly_defined_public_export`
/// excludes them. The header-built public export map already resolved the re-export target, so
/// this function joins it into the export seed without a second source scan.
#[allow(
    clippy::too_many_arguments,
    reason = "re-export projection keeps origins, module identity, active root, headers, symbols, provider context and identity tables separate"
)]
fn collect_reexport_bindings(
    source_module_origins: &SourceModuleOriginTable,
    module_origin: &StableModuleOriginIdentity,
    active_root_file_id: SourceId,
    sorted_headers: &[Header],
    module_symbols: &ModuleSymbols,
    source_provider_dependencies: &SourceProviderDependencySet<'_>,
    directly_projected_exports: &FxHashSet<(Option<PathId>, StringId)>,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Result<Vec<ReexportBinding>, InfrastructureFailure> {
    if module_symbols.file_module_membership.is_empty() {
        return Ok(Vec::new());
    }
    let Some(active_root_source) = module_symbols
        .source_paths_by_source_id
        .get(&active_root_file_id)
    else {
        return Ok(Vec::new());
    };
    let Some(active_module_root) = module_symbols
        .file_module_membership
        .get(active_root_source)
    else {
        return Ok(Vec::new());
    };
    // Index declaration headers once for re-export target lookup.
    let mut header_by_path: FxHashMap<&PathId, &Header> = FxHashMap::default();
    for header in sorted_headers {
        header_by_path.insert(&header.declaration_path, header);
    }

    let mut bindings = Vec::new();
    let context = ReexportBindingContext {
        source_module_origins,
        module_origin,
        active_module_root,
        module_symbols,
        header_by_path: &header_by_path,
        source_provider_dependencies,
        string_table,
        path_fork,
    };

    // Project prepared source locally, including flattened child re-exports. Provider
    // selections and external bindings still use their respective interface authorities.
    if let Some(entries) = module_symbols
        .module_root_public_exports
        .get(active_root_source)
    {
        for entry in entries {
            if directly_projected_exports.contains(&(entry.route, entry.export_name)) {
                continue;
            }
            collect_one_reexport_binding(&mut bindings, entry, &context)?;
        }
    }

    Ok(bindings)
}
struct ReexportBindingContext<'a> {
    source_module_origins: &'a SourceModuleOriginTable,
    module_origin: &'a StableModuleOriginIdentity,
    active_module_root: &'a PathId,
    module_symbols: &'a ModuleSymbols,
    header_by_path: &'a FxHashMap<&'a PathId, &'a Header>,
    source_provider_dependencies: &'a SourceProviderDependencySet<'a>,
    string_table: &'a StringTable,
    path_fork: &'a PathInternerFork,
}

struct ReexportBinding {
    binding: ExportBinding,
    provenance: Option<SourceSpan>,
    local_path: Option<PathId>,
}

/// Resolve a same-module source declaration or provider selection to an `ExportBinding`.
/// Provider selections retain the donor origin for closure; external targets use the separate
/// binding export lane.
fn collect_one_reexport_binding<'a>(
    bindings: &mut Vec<ReexportBinding>,
    entry: &PublicExportEntry,
    context: &ReexportBindingContext<'a>,
) -> Result<(), InfrastructureFailure> {
    let (target_path, provider_selection) = match &entry.target {
        PublicExportTarget::SourceDeclaration { path } => (path, None),
        PublicExportTarget::ProviderSelection {
            selection,
            source_name,
            diagnostic_path,
        } => (diagnostic_path, Some((selection, source_name))),
        // External targets are deferred to the binding-backed re-export owner.
        PublicExportTarget::External(_) => return Ok(()),
    };

    // Cross-module re-exports resolve through the immutable provider interface selected by
    // Stage 0. The origin remains provider-owned while this module owns the public alias.
    if let Some((dependency_selection, selected_name)) = provider_selection {
        let resolved_clause = context
            .source_provider_dependencies
            .resolve_clause(dependency_selection.shell)
            .ok_or_else(|| {
                InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                    "re-export binding construction: provider selection {:?} has no resolved provider",
                    dependency_selection
                ))
            })?;
        let provider_interface = context
            .source_provider_dependencies
            .interface(resolved_clause.provider)?;
        let selected_name_text = context.string_table.resolve(*selected_name);
        let view = context
            .source_provider_dependencies
            .binding_view(resolved_clause.provider)?;
        // The provider-side route is the authored clause's route beneath the provider facade;
        // the re-exporter's own `$export` route only decides where this binding publishes.
        let Some(provider_origin) = view
            .exported_origin(resolved_clause.route, selected_name_text)
            .cloned()
        else {
            if view
                .binding_export(resolved_clause.route, selected_name_text)
                .is_some()
            {
                return Ok(());
            }
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "re-export binding construction: completed provider interface {:?} has no public binding '{}' required by target {:?}",
                    provider_interface.module_origin, selected_name_text, target_path
                ),
            ));
        };
        let export_name = context.string_table.resolve(entry.export_name).to_owned();
        let route =
            stable_public_export_route(entry.route, context.path_fork, context.string_table);
        bindings.push(ReexportBinding {
            binding: ExportBinding::new(
                context.module_origin.clone(),
                route,
                export_name,
                provider_origin,
            ),
            provenance: view
                .export_diagnostic_provenance(resolved_clause.route, selected_name_text),
            local_path: None,
        });
        return Ok(());
    }

    // Source re-exports join the retained declaration header.
    let Some(header) = context.header_by_path.get(target_path) else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "re-export binding construction: source target {:?} has neither a local declaration header nor a completed provider interface",
                target_path
            ),
        ));
    };

    let Some(owner) = context
        .module_symbols
        .canonical_source_by_symbol_path
        .get(target_path)
        .and_then(|source| context.module_symbols.file_module_membership.get(source))
    else {
        return Ok(());
    };
    // A reached child has no separate draft in a flattened compilation. Its
    // declaration is prepared here, but the child still owns its stable origin.
    let reached =
        owner != context.active_module_root && context.source_module_origins.is_synthetic();
    if owner != context.active_module_root && !reached {
        return Ok(());
    }
    let file_id = header.tokens.source();
    let Some(target_origin) = context.source_module_origins.origin_for(file_id)? else {
        return Ok(());
    };
    // Helper declarations keep their role-neutral defining origin. Root-private declarations
    // stay qualified to the active root, so a paired root cannot re-export the other surface's
    // private declaration merely because both share package and logical path.
    if !reached && !target_origin.is_same_structural_module(context.module_origin) {
        return Ok(());
    }
    let Some(name) = context
        .path_fork
        .component(header.declaration_path)
        .map(|component| context.string_table.resolve(component))
    else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "re-export binding construction: a re-export target declaration has no resolvable defining name (path: {:?})",
                target_path
            ),
        ));
    };

    // Determine the declaration category from the header kind and build the origin.
    let origin = reexport_declaration_origin(header, target_origin, name)?;
    let export_name = context.string_table.resolve(entry.export_name).to_owned();
    let route = stable_public_export_route(entry.route, context.path_fork, context.string_table);

    bindings.push(ReexportBinding {
        binding: ExportBinding::new(context.module_origin.clone(), route, export_name, origin),
        provenance: header.name_span,
        local_path: Some(*target_path),
    });

    Ok(())
}

/// Resolve the stable origin for one re-exported declaration from its header kind.
///
/// WHAT: builds the `OriginDeclarationId` from the module origin and the declaration's defining
///       name. Receiver methods are excluded because they travel with their receiver surface.
fn reexport_declaration_origin(
    header: &Header,
    module_origin: &StableModuleOriginIdentity,
    defining_name: &str,
) -> Result<OriginDeclarationId, InfrastructureFailure> {
    match &header.kind {
        HeaderKind::Function { .. } => Ok(OriginDeclarationId::Function(
            OriginFunctionId::new_free(module_origin.clone(), defining_name.to_owned()),
        )),
        HeaderKind::Custom { .. } => Ok(OriginDeclarationId::Type(OriginTypeId::new(
            module_origin.clone(),
            defining_name.to_owned(),
            OriginTypeCategory::Custom,
        ))),
        HeaderKind::TypeAlias { .. } => Ok(OriginDeclarationId::Type(OriginTypeId::new(
            module_origin.clone(),
            defining_name.to_owned(),
            OriginTypeCategory::TransparentAlias,
        ))),
        HeaderKind::Constant { .. } => Ok(OriginDeclarationId::Constant(OriginConstantId::new(
            module_origin.clone(),
            defining_name.to_owned(),
        ))),
        HeaderKind::Trait { .. } => Ok(OriginDeclarationId::Trait(OriginTraitId::new(
            module_origin.clone(),
            defining_name.to_owned(),
        ))),
        // Non-declaration headers are not valid re-export targets.
        HeaderKind::StartFunction { .. } | HeaderKind::ConstTemplate { .. } => {
            Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "re-export binding construction: a re-export target is a non-declaration header kind (path: {:?})",
                    header.declaration_path
                ),
            ))
        }
    }
}

/// Resolve the stable origin for one directly-defined public free-namespace export declaration,
/// or `None` when the header is not a directly-defined public export.
///
/// Returns `None` for receiver methods (handled by the receiver-surface path), private
/// declarations, imported-module-root declarations, the compiler-owned entry and const templates.
fn free_export_declaration_origin(
    header: &Header,
    module_origin: &StableModuleOriginIdentity,
    module_symbols: &ModuleSymbols,
    defining_name: &str,
) -> Option<OriginDeclarationId> {
    if !is_directly_defined_public_export(header) {
        return None;
    }

    match &header.kind {
        HeaderKind::Function { .. } => {
            // A public function in the active module root's export surface is a free namespace
            // export unless it is a receiver method, which travels with its receiver type's
            // surface instead.
            if module_symbols
                .receiver_method_paths
                .contains(&header.declaration_path)
            {
                None
            } else {
                Some(OriginDeclarationId::Function(OriginFunctionId::new_free(
                    module_origin.clone(),
                    defining_name.to_owned(),
                )))
            }
        }
        HeaderKind::Custom { .. } => Some(OriginDeclarationId::Type(OriginTypeId::new(
            module_origin.clone(),
            defining_name.to_owned(),
            OriginTypeCategory::Custom,
        ))),
        HeaderKind::TypeAlias { .. } => Some(OriginDeclarationId::Type(OriginTypeId::new(
            module_origin.clone(),
            defining_name.to_owned(),
            OriginTypeCategory::TransparentAlias,
        ))),
        HeaderKind::Constant { .. } => Some(OriginDeclarationId::Constant(OriginConstantId::new(
            module_origin.clone(),
            defining_name.to_owned(),
        ))),
        HeaderKind::Trait { .. } => Some(OriginDeclarationId::Trait(OriginTraitId::new(
            module_origin.clone(),
            defining_name.to_owned(),
        ))),
        HeaderKind::StartFunction { .. } | HeaderKind::ConstTemplate { .. } => None,
    }
}

/// Whether a header is a public declaration authored directly in the active module root.
///
/// WHAT: narrows the export surface to the active module's own declarations. The active module
///       root is the file being compiled; imported-module-root headers belong to another
///       module's surface and are excluded. Only declarations marked with
///       `$export` are admitted. The declaration-kind gate is the shared
///       [`HeaderKind::is_authored_public_export_declaration`] owner so the header, AST and
///       semantic-origin public-export predicates cannot drift; this predicate keeps the
///       stage-local file-role and export-mode policy (active module root plus explicit `Public`
///       mode), which is narrower than the header and AST predicates that also accept
///       imported-module-root declarations. Non-declaration headers (start function, const
///       templates, trait relations) are rejected here and again by the category match in
///       `free_export_declaration_origin`.
fn is_directly_defined_public_export(header: &Header) -> bool {
    header.file_role.is_active_module_root()
        && header.export_mode.is_public()
        && header.kind.is_authored_public_export_declaration()
}

/// A deterministic rank for an exported declaration category, used only as a sort tiebreaker.
fn declaration_category_rank(origin: &OriginDeclarationId) -> u8 {
    match origin {
        OriginDeclarationId::Function(_) => 0,
        OriginDeclarationId::Type(_) => 1,
        OriginDeclarationId::Constant(_) => 2,
        OriginDeclarationId::Trait(_) => 3,
    }
}
/// Convert one authored facade-relative route path into the owned stable route value.
///
/// WHAT: renders the path-table identity with the canonical `/` join and maps the absent route to
///       the facade root.
/// WHY: header facts retain boundary-local `PathId`s, but export bindings cross module and build
///      boundaries. This is the one conversion point between those two representations.
fn stable_public_export_route(
    route: Option<PathId>,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
) -> PublicExportRoute {
    match route {
        None => PublicExportRoute::ROOT,
        Some(path) => PublicExportRoute::from_canonical_spelling(path_fork.render_portable(
            path,
            string_table,
            &mut Vec::new(),
        )),
    }
}

fn path_name<'a>(
    path: PathId,
    path_fork: &PathInternerFork,
    string_table: &'a StringTable,
) -> Option<&'a str> {
    path_fork
        .component(path)
        .map(|component| string_table.resolve(component))
}
