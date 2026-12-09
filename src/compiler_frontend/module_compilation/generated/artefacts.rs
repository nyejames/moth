//! Compiler-produced generated-function results.
//!
//! WHAT: the sidecar payload for one concrete generic executable, the completed record that pairs
//!       it with its exact borrow summary, its dense index and the delta of everything one
//!       successful module transaction produced.
//! WHY:  materialisation, HIR validation, borrow analysis and summary convergence are compiler
//!       semantics, so their results are compiler values. The build system aggregates,
//!       deduplicates, stores and publishes these records at its compilation boundary; it never
//!       produces or mutates their semantic content.

use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::environment::TypeEnvironmentRemapCache;
use crate::compiler_frontend::module_compilation::artefact::Module;
use crate::compiler_frontend::public_call_summary::CallAllocationAdmission;
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::public_call_summary::typed::lane::{
    OrderedDescriptor, OrderedProvider,
};
use crate::compiler_frontend::semantic_identity::GeneratedFunctionIdentity;
use crate::compiler_frontend::source::FrozenIdentityHandle;
use crate::compiler_frontend::symbols::path_interner::PathIdRemap;
use crate::compiler_frontend::symbols::string_interning::StringIdRemap;
use std::sync::Arc;
/// One independently lowered concrete generic executable.
///
/// The stable identity is stored beside, rather than rediscovered from, its HIR module.
pub(crate) struct GeneratedFunctionSidecar {
    pub(crate) identity: GeneratedFunctionIdentity,
    pub(crate) module: Module,
    /// Frozen source identity for the declaring domain whose spans this sidecar carries.
    ///
    /// WHAT: the handle installed by materialisation, before the boundary freezes its sources.
    /// WHY: verification resolves authored statement spans against the owner that issued them;
    ///      reinterpreting a donor `SourceId` through the requester database would silently miss
    ///      a region or select the wrong source text.
    source_owner: FrozenIdentityHandle,
}

impl GeneratedFunctionSidecar {
    pub(crate) fn new(identity: GeneratedFunctionIdentity, module: Module) -> Self {
        Self {
            identity,
            module,
            source_owner: FrozenIdentityHandle::new(),
        }
    }

    pub(crate) fn with_source_owner(mut self, source_owner: FrozenIdentityHandle) -> Self {
        self.source_owner = source_owner;
        self
    }

    pub(crate) fn source_owner(&self) -> &FrozenIdentityHandle {
        &self.source_owner
    }

    pub(crate) fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.module.remap_path_ids(remap);
    }

    pub(crate) fn remap_string_ids_with_type_environment_cache(
        &mut self,
        remap: &StringIdRemap,
        type_environment_cache: &mut TypeEnvironmentRemapCache,
    ) {
        self.module
            .remap_string_ids_with_type_environment_cache(remap, type_environment_cache);
    }
}

/// Dense index of one completed generated function inside a boundary store or module transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct GeneratedFunctionId(usize);

impl GeneratedFunctionId {
    pub(crate) fn new(index: usize) -> Self {
        Self(index)
    }

    pub(crate) fn index(self) -> usize {
        self.0
    }
}

/// One completed generated function with its exact identity, summary and sidecar.
///
/// WHAT: keeps the three facts one coherent record so a boundary can never align a summary with
///       the wrong sidecar or leave one of them orphaned.
/// WHY: generated summaries and sidecars are published transactionally; storing them as one row
///      removes separate publication paths and later reconstruction of the generated owner.
pub(crate) struct CompletedGeneratedFunction {
    pub(crate) identity: GeneratedFunctionIdentity,
    pub(crate) summary: PublicCallSummary,
    pub(crate) sidecar: GeneratedFunctionSidecar,
}

impl CompletedGeneratedFunction {
    pub(super) fn ordered_descriptor(&self) -> Option<&Arc<OrderedDescriptor>> {
        let executable = &self.sidecar.module.executable;
        let root = *executable
            .hir
            .function_ids_by_generated
            .get(&self.identity)?;
        executable.borrow_analysis.metadata.ordered_descriptor(root)
    }

    pub(super) fn ordered_void_helper(&self) -> Option<&Arc<()>> {
        self.sidecar
            .module
            .executable
            .hir
            .ordered_void_helpers
            .get(&self.identity)
    }
}

/// Every generated function one successful module compilation completed.
///
/// WHAT: the newly completed identities, exact summaries and sidecars produced inside one module
///       transaction, in deterministic completion order.
/// WHY: a diagnosed module publishes nothing, so the delta is the compiler's all-or-nothing
///      handoff. The build boundary remaps it with the rest of the module result and commits it
///      atomically beside the base artefact.
pub(crate) struct GeneratedFunctionDelta {
    records: Vec<CompletedGeneratedFunction>,
}

impl GeneratedFunctionDelta {
    pub(crate) fn from_records(records: Vec<CompletedGeneratedFunction>) -> Self {
        Self { records }
    }

    pub(crate) fn records(&self) -> &[CompletedGeneratedFunction] {
        &self.records
    }

    pub(crate) fn into_records(self) -> Vec<CompletedGeneratedFunction> {
        self.records
    }

    pub(crate) fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        for record in &mut self.records {
            record.sidecar.remap_path_ids(remap);
        }
    }
    pub(crate) fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        let mut type_environment_cache = TypeEnvironmentRemapCache::default();
        for record in &mut self.records {
            record
                .sidecar
                .remap_string_ids_with_type_environment_cache(remap, &mut type_environment_cache);
        }
    }
}

/// Validate one completed generated record as a publishable executable row.
///
/// WHAT: proves the sidecar HIR contains exactly one generated root mapping for this identity,
///       that the root `FunctionId` is in range, and that the record's summary is the exact borrow
///       summary of that generated root.
/// WHY: generated summaries and sidecars publish together, so a boundary store must never accept a
///      sidecar whose root identity or summary cannot back the record. The proof reads compiler
///      semantic state, so the compiler owns it and the build boundary calls it during preflight.
pub(crate) fn validate_completed_generated_record(record: &CompletedGeneratedFunction) {
    let hir = &record.sidecar.module.executable.hir;

    let mut roots = hir.function_ids_by_generated.iter();
    let Some((root_identity, function_id)) = roots.next() else {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "Generated sidecar {:?} has no generated root executable identity",
            record.identity
        );
    };
    if roots.next().is_some() {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "Generated sidecar {:?} presents more than one generated root identity",
            record.identity
        );
    }
    if root_identity != &record.identity {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "Generated sidecar root identity {:?} disagrees with its record identity {:?}",
            root_identity,
            record.identity
        );
    }
    if function_id.0 as usize >= hir.functions.len() {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "Generated sidecar {:?} references out-of-range HIR FunctionId {}",
            record.identity,
            function_id.0
        );
    }

    let exact_summary = record
        .sidecar
        .module
        .executable
        .borrow_analysis
        .analysis
        .public_call_summaries
        .get(function_id)
        .unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated function {:?} has no exact borrow summary",
                record.identity
            )
        });
    if exact_summary != &record.summary {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "Generated function {:?} summary disagrees with its sidecar borrow summary",
            record.identity
        );
    }
    let expected = record.ordered_descriptor();
    if expected.is_some_and(|descriptor| {
        !matches!(&descriptor.provider, OrderedProvider::Generated(provider) if provider == &record.identity)
    }) {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "Generated allocation descriptor belongs to a different root than {:?}",
            record.identity,
        );
    }
    let facts = record.summary.return_alias.facts();
    if expected.is_some() && facts.is_none() {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "Generated ordered callable {:?} still has pending facts",
            record.identity,
        );
    }
    if (expected.is_some()
        || facts.is_some_and(|facts| {
            facts.success.contains_ordered() || facts.error.contains_ordered()
        }))
        && let Err(error) = CallAllocationAdmission::new_with_ordered(
            &record.summary.parameters,
            facts,
            None,
            expected,
        )
        .and_then(|admission| admission.transition(Some(exact_summary)))
    {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "Generated function {:?} has invalid allocation authority: {}",
            record.identity,
            error.message,
        );
    }
}

#[cfg(test)]
#[path = "tests/artefacts_tests.rs"]
mod tests;
