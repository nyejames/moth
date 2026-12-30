//! External import provider trait and associated request/response types.
//!
//! WHAT: defines the contract between the compiler and builder-registered providers that
//!       resolve non-Moth source files into typed external package surfaces.
//! WHY: keeps the provider API general so JS, WIT, Rust, and host-manifest providers all
//!      fit the same shape without leaking JS-specific concepts into the trait.

use crate::builder_surface::external_import_providers::provider_sources::ProviderSourceRegistrar;
use crate::builder_surface::package_metadata::PackageSetMembership;
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::compiler_frontend::compiler_messages::diagnostic_bag::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::external_packages::{
    ExternalFunctionId, ExternalPackageId, ExternalPackageRegistry, ExternalTypeId,
};
use crate::compiler_frontend::paths::resource_identity::PortableResourcePath;
use crate::compiler_frontend::paths::resource_identity::StableResourceOriginId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use std::path::PathBuf;
use std::sync::Arc;

/// Stable kind key for an external import provider.
///
/// WHAT: identifies which provider produced a result so caches, diagnostics, and backend
///       emission can reason about the source without inspecting file extensions.
/// WHY: provider kinds are builder extension points. Keeping this as an owned key avoids
/// hard-coding every future provider family into the compiler core.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExternalImportProviderKind(pub String);

impl ExternalImportProviderKind {
    /// Creates a provider kind key.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Borrows the provider kind as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for ExternalImportProviderKind {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<&str> for ExternalImportProviderKind {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

/// Newtype for a file extension supported by an external import provider.
///
/// WHAT: wraps an owned extension string such as `"js"` or `"wit"`.
/// WHY: distinguishes raw extension strings from other strings at the type level.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExternalFileExtension(pub String);

impl ExternalFileExtension {
    /// Borrows the extension as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for ExternalFileExtension {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for ExternalFileExtension {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

/// Input facts passed to a provider when resolving a single external import.
///
/// WHAT: carries the import path, the portable logical source identity, and the canonical
///       filesystem location. A source span is retained when the request came from authored
///       source so provider diagnostics can point back to the requesting Moth import.
/// WHY: context structs avoid long parameter lists and keep the trait stable.
#[derive(Debug, Clone)]
pub struct ExternalImportRequest {
    /// The import path as written in source (e.g. `@canvas/drawing.js`).
    pub import_path: String,
    /// For providers whose binding namespace is local to each supplying source package.
    pub(crate) binding_scope:
        Option<crate::compiler_frontend::semantic_identity::StablePackageIdentity>,
    /// Portable, entry-root-relative logical path of the source inside its owning project.
    ///
    /// WHAT: the forward-slash spelling Stage 0 derives from the canonical file, independent
    ///       of the checkout root the file was found under.
    /// WHY: stable package and runtime-asset identity must come from this spelling; the
    ///       canonical path varies per checkout and must remain a byte-source IO fact only.
    pub(crate) logical_source_path: PortableResourcePath,
    /// Canonical absolute path to the external source file.
    pub canonical_source_path: PathBuf,
    /// Exact authored source span of the import statement, when source-owned.
    pub source_span: Option<SourceSpan>,
}

/// Mutable context available during provider resolution.
///
/// WHAT: gives the provider access to the shared external package registry and the
///       build-owned cache so it can register new packages and reuse previous results.
/// WHY: provider results must feed into the same `ExternalPackageRegistry` that AST
///      and HIR consume, and caching must be build-scoped.
pub struct ExternalImportProviderContext<'a> {
    pub package_registry: &'a mut ExternalPackageRegistry,
    pub cache: &'a mut super::cache::ExternalImportProviderCache,
    /// Caller-owned discovery fork the provider must intern diagnostic paths into.
    ///
    /// WHAT: the mutable `PathInternerFork` of the discovery domain that invoked the provider.
    /// WHY: provider diagnostics carry `PathId`s; interning the logical source path here keeps
    ///      every returned ID resolvable by the caller's frozen path table.
    pub path_fork: &'a mut PathInternerFork,
    pub string_table: &'a mut StringTable,
    /// Stage 0's provider-owned source registration service.
    ///
    /// Production discovery always supplies this service. Synthetic provider tests that never
    /// exercise source-backed diagnostics pass `None`.
    pub provider_sources: Option<&'a mut dyn ProviderSourceRegistrar>,
}
impl ExternalImportProviderContext<'_> {
    /// Capture diagnostics against the identity tables owned by this provider invocation.
    ///
    /// Provider failures cross Stage 0 as prepared batches, so path-bearing diagnostics must
    /// snapshot the caller's fork before the provider context is dropped.
    pub(crate) fn capture_diagnostic_failure(
        &mut self,
        diagnostics: DiagnosticBag,
    ) -> PreparedFailure {
        match PreparedDiagnosticBatch::capture_with_required_paths(
            diagnostics,
            self.string_table.take_for_handoff(),
            None,
            || Some(Arc::new(self.path_fork.shared_table())),
        ) {
            Ok(batch) => PreparedFailure::Diagnosed(batch),
            Err(error) => PreparedFailure::Infrastructure(error.into()),
        }
    }
}

impl std::fmt::Debug for ExternalImportProviderContext<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ExternalImportProviderContext")
            .field("package_registry", &"...")
            .field("path_fork", &"...")
            .field("string_table", &"...")
            .field("provider_sources", &"...")
            .finish()
    }
}

/// General trait for resolving non-Moth source files into typed external imports.
///
/// WHAT: every builder-registered provider (JS, WIT, etc.) implements this trait.
/// WHY: keeps the compiler frontend agnostic to the exact syntax of external files.
///
/// Implementations must be `Send + Sync` because provider registries are stored in
/// `BuilderSurface` and may be cloned and shared across compilation jobs.
pub trait ExternalImportProvider: Send + Sync + std::fmt::Debug {
    /// Returns the general kind of this provider.
    fn kind(&self) -> ExternalImportProviderKind;

    /// Returns the file extensions this provider can handle.
    ///
    /// Examples: `["js"]` for a JavaScript provider, `["wit"]` for a WIT provider.
    fn supported_extensions(&self) -> &[ExternalFileExtension];

    /// Include the source package in the binding and cache identities, independently of
    /// the output path. Existing providers that share a file across boundaries opt out.
    fn package_scoped_bindings(&self) -> bool {
        false
    }

    /// Returns `Ok(None)` when the provider declines this request (e.g. the file extension
    /// matches but the content is unrecognizable). Returns a typed premerge failure carrying
    /// prepared diagnostics or infrastructure errors when resolution fails.
    fn resolve_external_import(
        &self,
        request: ExternalImportRequest,
        context: &mut ExternalImportProviderContext,
    ) -> Result<Option<ResolvedExternalImport>, PreparedFailure>;
}

/// Original UTF-8 offsets of one validated export in its provider source. These are not
/// offsets in the Moth importer or in the assembled binary.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct WasmExportSite {
    pub export: String,
    pub line: u32,
    pub column: u32,
    pub annotation: std::ops::Range<usize>,
    pub declaration: std::ops::Range<usize>,
}

/// One immutable assembly shared across aliases and selected entry views. The optional
/// compiler-owned leaf is linked only for a module that imports its registered function.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PreparedWasmAsset {
    pub logical_source_path: PortableResourcePath,
    pub output_path: PathBuf,
    pub bytes: Vec<u8>,
    pub source_map: Vec<WasmExportSite>,
    pub helper: Option<Arc<PreparedWasmAsset>>,
    pub fingerprint: u64,
}

impl PreparedWasmAsset {
    pub(crate) fn export_site(&self, export: &str) -> Option<&WasmExportSite> {
        self.source_map
            .binary_search_by(|site| site.export.as_str().cmp(export))
            .ok()
            .map(|index| &self.source_map[index])
    }
}

/// Identity for a runtime asset that the backend must emit.
///
/// WHAT: carries the stable provider-owned semantic identity of one generated asset, its
///       physical byte source, and the asset kind backends dispatch on.
/// WHY: separates asset tracking from package symbol metadata so backends can emit JS, WIT,
///      or other asset kinds using the same general model. The stable provider origin is the
///      semantic key; the canonical source path is a byte-source IO fact only.
#[derive(Debug, Clone)]
pub struct RuntimeAssetIdentity {
    /// Stable provider-owned origin whose logical path is the declared output path.
    pub(crate) origin: StableResourceOriginId,
    /// Byte-source path to the asset file, never identity.
    ///
    /// Provider and Stage 0 paths are canonical. A compiler-shipped registration may instead name
    /// an installed alias spelling; the build-owned registry resolves aliases to one canonical
    /// read record at the first content read.
    pub canonical_source_path: PathBuf,
    /// Registration provenance of the asset's package-set membership.
    ///
    /// Compiler-shipped runtime assets set this explicitly at registration. It is never inferred
    /// from the canonical path, a package prefix or a builder identity.
    pub(crate) package_set_membership: PackageSetMembership,
    /// General asset category used by backends to decide emission strategy.
    /// Examples: `"js"`, `"wit"`, `"rust"`.
    pub asset_kind: String,
    /// Present for assembled WAT. Its original text is never a deployable byte source.
    pub(crate) wasm: Option<Arc<PreparedWasmAsset>>,
    /// Stage 0 stamps the boundary that owns the import span. This is independent
    /// of the binding package that owns the generated resource.
    pub(crate) source_domain:
        Option<Arc<crate::compiler_frontend::semantic_identity::StablePackageIdentity>>,
    /// Exact authored span of the import that requested the asset, when source-owned.
    pub source_span: Option<SourceSpan>,
}

/// A runtime module import required by an external resolved import.
///
/// WHAT: records that generated backend glue must import specific symbols from a
///       registered core runtime module.
/// WHY: general enough for JS core modules, Wasm host imports, or other runtime
///      scaffolding without hard-coding JS import syntax.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RequiredRuntimeImport {
    /// Runtime module name, e.g. `"@moth/runtime"`.
    pub module_name: String,
    /// Symbols imported from that module, e.g. `["mothOk", "mothErr"]`.
    pub imported_names: Vec<String>,
}

/// Metadata for a builder-runtime package that needs runtime asset/glue emission.
///
/// WHAT: carries the minimal data needed to synthesize a `ModuleExternalImport` for
///       builder-owned packages that are registered directly in the registry.
/// WHY: builder-runtime packages and provider-resolved packages share the same backend
///      emission path, but builder-runtime packages never go through a provider.
#[derive(Debug, Clone)]
pub struct BuilderRuntimePackageMetadata {
    pub package_id: ExternalPackageId,
    pub runtime_asset: Option<RuntimeAssetIdentity>,
    pub required_runtime_imports: Vec<RequiredRuntimeImport>,
}

/// Result of resolving a single external import through a provider.
///
/// WHAT: carries the stable external IDs, asset identity, and metadata discovered
///       by parsing one external source file.
/// WHY: the compiler frontend uses only these IDs and metadata; it never sees raw
///      file syntax or paths after resolution.
#[derive(Debug, Clone)]
pub struct ResolvedExternalImport {
    /// The package that contains all symbols discovered in this file.
    pub package_id: ExternalPackageId,
    /// Opaque external types exported by this file.
    pub exported_types: Vec<ExternalTypeId>,
    /// Free functions exported by this file.
    pub exported_free_functions: Vec<ExternalFunctionId>,
    /// Optional runtime asset that the backend must emit.
    pub runtime_asset: Option<RuntimeAssetIdentity>,
    /// Runtime module imports that generated glue must include.
    pub required_runtime_imports: Vec<RequiredRuntimeImport>,
}
