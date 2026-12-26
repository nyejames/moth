//! Compiler-produced module artefact lanes.
//!
//! WHAT: the sealed value one successful module compilation returns — executable state, backend-
//!       neutral link facts, compiler metadata and the published public interface.
//! WHY:  the compiler design overview defines these as compiler result lanes. Declaring them here
//!       lets semantic compilation build them without a dependency back into the build system,
//!       which stores, remaps and publishes them but never produces them.

use crate::builder_surface::external_import_providers::provider::{
    RequiredRuntimeImport, RuntimeAssetIdentity,
};
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckReport;
use crate::compiler_frontend::analysis::numeric_proofs::NumericProofs;
use crate::compiler_frontend::ast::generic_functions::ModuleMaterialisationContext;
use crate::compiler_frontend::builder_root_slots::{BuilderRootSlotName, ConstFragmentDestination};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::environment::{
    TypeEnvironment, TypeEnvironmentRemapCache,
};
use crate::compiler_frontend::external_packages::{ExternalPackageId, ExternalPackageRegistry};
use crate::compiler_frontend::folded_value::OwnedFoldedString;
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::reachability::HirModuleLinkFacts;
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use crate::compiler_frontend::module_metadata::{HirLoweringMetadata, ModuleDocFragment};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::public_interface::PublicSemanticInterface;
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathIdRemap, PathTable};
use crate::compiler_frontend::symbols::string_interning::StringIdRemap;

use std::path::PathBuf;
use std::sync::Arc;

/// Frontend output for one module root ready for backend lowering.
///
/// Executable state pairs typed HIR with its resources, types and borrow facts. Link facts carry
/// runtime import candidates and per-function facts. Compiler metadata owns const entry fragments,
/// root activity, documentation and materialisation context. These lanes let backends consume the
/// same module payload across project types.
pub(crate) struct Module {
    pub(crate) executable: ModuleExecutable,
    pub(crate) link_facts: ModuleLinkFacts,
    pub(crate) metadata: ModuleCompilerMetadata,
}

impl Module {
    pub(crate) fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.executable.remap_path_ids(remap);
        self.metadata.remap_path_ids(remap);
    }

    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        self.remap_string_ids_with_type_environment_cache(
            remap,
            &mut TypeEnvironmentRemapCache::default(),
        );
    }

    pub(crate) fn remap_string_ids_with_type_environment_cache(
        &mut self,
        remap: &StringIdRemap,
        type_environment_cache: &mut TypeEnvironmentRemapCache,
    ) {
        increment_frontend_counter(FrontendCounter::ModuleRemapStringIdsCalls);

        self.executable
            .remap_string_ids_with_type_environment_cache(remap, type_environment_cache);
        self.link_facts.functions.remap_string_ids(remap);
    }
}

/// One successful canonical module artefact.
///
/// WHAT: pairs the backend-neutral executable/link/metadata lanes with the immutable API surfaces
///       the module's present facade roots published to later graph waves.
/// WHY: provider publication must point at a complete success value without retaining diagnostics
///      in a semantic artefact. An entry-only module publishes neither surface, and each surface
///      is present exactly when its facade root exists.
pub(crate) struct CompiledModuleArtifact {
    pub(crate) module: Module,
    /// The normal `@mod` facade surface, present exactly when the module owns a normal root.
    pub(crate) normal_interface: Option<PublicSemanticInterface>,
    /// The support `@package` facade surface, present exactly when the module owns a support root.
    pub(crate) support_interface: Option<PublicSemanticInterface>,
}

/// Module-local executable semantic state: validated HIR, paired type environment and borrow
/// facts.
///
/// WHAT: the sole owner of the typed HIR, its paired `TypeEnvironment`, the resource table that
///       issues every structural-string `ResourceId`, and the `BorrowCheckReport` produced by
///       borrow validation.
/// WHY: keeping the table here pairs every dense resource handle with the HIR that carries it,
///      while keeping HIR/type/borrow/resource state together for backend lowering.
pub(crate) struct ModuleExecutable {
    pub(crate) hir: HirModule,
    pub(crate) resource_table: ModuleResourceTable,
    pub(crate) type_environment: TypeEnvironment,
    pub(crate) borrow_analysis: BorrowCheckReport,
    /// Conservative bounded-integer proof facts computed from this exact validated HIR.
    ///
    /// WHAT: proven-safe operation and narrowing facts keyed by their statement or Invoke
    ///       operation's HIR node identity. An empty table retains every otherwise-required check.
    /// WHY: the compiler service computes the table from final validated HIR after private-lane
    ///      installation and convergence, before publication, so backends consume facts paired
    ///      with the exact operations they lower. Facts carry no interned strings, paths or dense
    ///      layouts, so they need no remap when the executable is published.
    pub(crate) numeric_proofs: NumericProofs,
    /// Immutable path identity table shared by the enclosing project/package compilation boundary.
    /// It covers every `PathId` retained by this executable after publication.
    ///
    /// The semantic compiler owns a module-local fork while producing the executable. The build
    /// publication tail installs one merged boundary table here and shares that `Arc` across
    /// completed module and generated-sidecar artefacts before backend consumption.
    pub(crate) path_table: Arc<PathTable>,
}

impl ModuleExecutable {
    /// Remap every path identity retained by the executable lane after publication merge.
    pub(crate) fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.hir.remap_path_ids(remap);
        self.type_environment.remap_path_ids(remap);
    }

    /// Remap interned string IDs after string-table merging.
    ///
    /// WHY: HIR, type identity and borrow-fact source locations remap exactly once here.
    pub(crate) fn remap_string_ids_with_type_environment_cache(
        &mut self,
        remap: &StringIdRemap,
        type_environment_cache: &mut TypeEnvironmentRemapCache,
    ) {
        self.hir.remap_string_ids(remap);
        self.type_environment
            .remap_string_ids_with_cache(remap, type_environment_cache);
        self.borrow_analysis.remap_string_ids(remap);
    }
}

/// Backend-neutral link facts for one compiled module.
///
/// WHAT: owns deterministic base-function facts, available external runtime import candidates
///       and the effective external package registry resolved for this module.
/// WHY: entry assembly derives exact reachable unions from the function facts while backend
///      validation and lowering still need the same external symbol definitions the frontend used.
pub(crate) struct ModuleLinkFacts {
    /// Effective external package registry after provider resolution for this module.
    ///
    /// WHY: provider-backed import discovery mutates the registry during Stage 0; the module
    ///      must carry the effective registry so backends validate and lower against the same
    ///      symbols the frontend resolved, rather than reconstructing a fresh registry that
    ///      loses provider-created packages. The registry is carried whole, not as stable
    ///      binding identities.
    pub(crate) external_package_registry: Arc<ExternalPackageRegistry>,
    /// All provider and builder runtime imports available to this module's executable functions.
    /// Entry assembly filters these candidates through per-function reachability before any
    /// runtime asset, import-map or glue consumer sees them.
    pub(crate) external_import_candidates: Vec<ModuleExternalImport>,
    /// Direct facts for every base HIR function in deterministic function-ID order.
    pub(crate) functions: HirModuleLinkFacts,
}

/// Non-HIR compiler and builder-facing metadata for one compiled module.
///
/// WHAT: owns the optional entry-root metadata, resolved documentation fragments and the
///       declaring-module materialisation context.
/// WHY: these are compiler-metadata lanes, not executable HIR state or link facts. Consolidating
///      them into one owned lane on the `Module` payload keeps HIR limited to executable/semantic
///      IR and gives backend assembly a single metadata owner. Entry metadata is an explicit
///      typed absence for API-only and support-only modules, so no consumer can mistake the
///      preparation anchor for an executable entry.
pub(crate) struct ModuleCompilerMetadata {
    /// Start-bearing root metadata. Present exactly when this module owns an entry root or an
    /// explicitly selected synthetic application source; `None` for API-only and support-only
    /// modules.
    pub(crate) entry: Option<EntryRootMetadata>,
    #[allow(dead_code)] // Retained for deferred documentation-metadata consumers.
    pub(crate) doc_fragments: Vec<ModuleDocFragment>,
    /// Self-contained declaring-module semantics used by generated-function materialisation.
    ///
    /// Shared by `Arc` so the boundary materialisation registry can keep resolving templates while
    /// the build system's artefact storage grows behind it.
    pub(crate) materialisation_context: Option<Arc<ModuleMaterialisationContext>>,
}

/// Entry-root metadata carried only by a module with a start-bearing root.
///
/// WHAT: owns the resolved entry path, resolved const top-level fragments with their body/named
///       destinations and authored spans, and the header-derived dormant root activity.
/// WHY: an entryless module has no dormant start, no entry fragment schedule and no entry path,
///      so these facts live behind one typed presence rather than as empty placeholders.
pub(crate) struct EntryRootMetadata {
    /// Canonical entry file: a project-local `@entry.moth`, or the explicitly selected source of
    /// a synthetic single-file compilation.
    pub(crate) entry_point: PathBuf,
    /// The entry file in its boundary's source database, for diagnostics about the whole entry.
    pub(crate) entry_source: SourceId,
    pub(crate) const_top_level_fragments: Vec<ResolvedConstFragment>,
    /// Required destinations this root leaves unsupplied. Only an entry selected for output
    /// owes them, so a dormant root records the fact without reporting it.
    pub(crate) missing_required_slots: Vec<BuilderRootSlotName>,
    pub(crate) root_activity: ModuleRootActivity,
}

impl ModuleCompilerMetadata {
    pub(crate) fn from_hir_lowering(
        entry: Option<EntryRootMetadata>,
        lowering_metadata: HirLoweringMetadata,
        materialisation_context: Option<Arc<ModuleMaterialisationContext>>,
    ) -> Self {
        Self {
            entry,
            doc_fragments: lowering_metadata.doc_fragments,
            materialisation_context,
        }
    }

    /// Borrow the entry metadata, or report that an entry consumer received an entryless module.
    ///
    /// WHY: entry selection, HTML artefact planning and entry resource assembly are only valid
    ///      for a start-bearing root. Callers must receive the typed absence rather than
    ///      fabricating an entry path or an empty fragment schedule.
    pub(crate) fn require_entry(
        &self,
        consumer: &str,
    ) -> Result<&EntryRootMetadata, InfrastructureFailure> {
        self.entry.as_ref().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::ProjectBuildAssembly,
                format!("{consumer} received a module without entry metadata"),
            )
        })
    }

    /// WHY: entry metadata owns its remapped fields; `entry_point` is a `PathBuf`, const-fragment
    ///      spans are global, values are already owned folded strings and root activity has no
    ///      interned fields. Documentation targets and the materialisation context carry path
    ///      identities, so both are rewritten through the supplied remap.
    pub(crate) fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        for fragment in &mut self.doc_fragments {
            fragment.target.remap_path_ids(remap);
        }
        if let Some(context) = &mut self.materialisation_context {
            Arc::make_mut(context).remap_path_ids(remap);
        }
    }
}

/// Header-derived runtime-fragment metadata for one compiled entry root.
///
/// WHAT: records how many runtime fragments the entry root contributes.
/// WHY: the HTML JS and Wasm emitters stage runtime fragments by insertion count, so the count
///      travels from header preparation instead of being rescanned from tokens or HIR.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ModuleRootActivity {
    pub(crate) runtime_fragment_count: usize,
}

/// A resolved const top-level fragment: an owned value, its destination, its authored source
/// span and runtime insertion index.
///
/// WHAT: carries the fully resolved owned value, the validated default body or named builder
///       destination, the authored source span when available, and the count of runtime
///       fragments that precede it in source order.
/// WHY: builders merge body fragments with the runtime fragment list using the insertion index
///      to reconstruct source-order interleaving. Named destinations stay out of body rendering
///      but remain in the module artefact for builder-specific interpretation and resource
///      liveness.
pub(crate) struct ResolvedConstFragment {
    /// Number of runtime fragments preceding this const fragment in source order.
    pub runtime_insertion_index: usize,
    /// Default body lane or one builder-registered named destination.
    pub destination: ConstFragmentDestination,
    /// The authored source span of this const fragment, when available.
    pub span: Option<SourceSpan>,
    /// The owned value this fragment supplies.
    pub value: ResolvedConstFragmentValue,
}

/// The owned value of one const fragment.
///
/// WHY: text destinations, including the body, stay on the structural string path. Every other
///      destination receives a typed constant which outlives the module's value store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ResolvedConstFragmentValue {
    Text(OwnedFoldedString),
    Typed(Box<ResolvedTypedConstant>),
}

impl ResolvedConstFragmentValue {
    /// The structural text of a destination which was declared to receive text.
    pub(crate) fn require_text(&self) -> Result<&OwnedFoldedString, InfrastructureFailure> {
        match self {
            Self::Text(text) => Ok(text),
            Self::Typed(_) => Err(InfrastructureFailure::internal(
                CompilerStage::ProjectBuildAssembly,
                "a text destination received a typed const fragment",
            )),
        }
    }
}

/// A typed destination constant with no module-local identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedTypedConstant {
    pub(crate) value: PublicFoldedValue,
    #[allow(dead_code)] // Read by the builders which declare typed destinations.
    pub(crate) type_identity: CanonicalTypeIdentity,
    /// The authored site of each element, when the value is a collection or an optional one. The
    /// public value graph carries no source positions.
    pub(crate) element_spans: Vec<Option<SourceSpan>>,
}

impl ResolvedTypedConstant {
    /// Each element with its own site, when the value has sited elements.
    pub(crate) fn sited_elements(
        &self,
    ) -> Option<impl Iterator<Item = (&PublicFoldedValue, Option<SourceSpan>)>> {
        let mut value = &self.value;
        let elements = loop {
            value = match value {
                PublicFoldedValue::Collection(elements) => break elements,
                PublicFoldedValue::OptionSome(inner)
                | PublicFoldedValue::AllocationCoercion { value: inner, .. } => inner,
                _ => return None,
            };
        };
        (elements.len() == self.element_spans.len())
            .then(|| elements.iter().zip(self.element_spans.iter().copied()))
    }
}

/// Backend-facing identity for one external import used by a compiled module.
///
/// WHAT: carries the backend-facing identity for a provider-resolved external import after
///       deduplication across a module's source files.
/// WHY: backends emit runtime assets and generated glue based on this metadata without needing
///      the full per-source-file resolution table.
#[derive(Debug, Clone)]
// Kept ahead of the backend handoff: external provider/runtime metadata is recorded by the
// frontend, while the current HTML path only reads the subset it can lower.
pub(crate) struct ModuleExternalImport {
    pub(crate) package_id: ExternalPackageId,
    pub(crate) runtime_asset: Option<RuntimeAssetIdentity>,
    pub(crate) required_runtime_imports: Vec<RequiredRuntimeImport>,
}

#[cfg(test)]
#[path = "tests/artefact_tests.rs"]
mod tests;
