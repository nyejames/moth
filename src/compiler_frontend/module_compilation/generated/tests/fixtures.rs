//! Shared fixtures for generated-function tests.
//!
//! WHY: the compiler's module transaction and the build system's boundary store both need real
//!      generated identities, summaries and sidecars. One fixture owner keeps the two focused test
//!      suites building the same shapes.

use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckReport;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionReturnContract};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::reachability::HirModuleLinkFacts;
use crate::compiler_frontend::module_compilation::artefact::{
    Module, ModuleCompilerMetadata, ModuleExecutable, ModuleLinkFacts,
};
use crate::compiler_frontend::module_compilation::generated::artefacts::{
    CompletedGeneratedFunction, GeneratedFunctionId, GeneratedFunctionSidecar,
};
use crate::compiler_frontend::module_compilation::generated::known::KnownGeneratedFunctions;
use crate::compiler_frontend::module_compilation::generated::transaction::GeneratedRequestFacts;
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::public_call_summary::typed::{
    TypedCallAllocationFacts,
    lane::{Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{
    FunctionReturnAliasSummary, PublicCallSummary,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, GeneratedFunctionIdentity, ModulePrivateExecutableCategory,
    ModulePrivateExecutableIdentity, ModuleRootRole, StableModuleOriginIdentity,
    StablePackageIdentity,
};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;

use moth_lexical::numeric::fixed_scalar::FixedScalar;
use rustc_hash::FxHashMap;
use std::sync::Arc;

pub(crate) fn assert_compiler_bug<T>(
    stage: crate::compiler_frontend::compiler_messages::CompilerStage,
    expected_message: &str,
    operation: impl FnOnce() -> T,
) {
    let payload = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(operation)) {
        Ok(_) => panic!("expected a compiler bug with message {expected_message}"),
        Err(payload) => payload,
    };
    let report = payload
        .downcast::<crate::compiler_frontend::compiler_messages::compiler_bug::CompilerBugReport>()
        .unwrap_or_else(|_| panic!("expected a CompilerBugReport payload"));
    assert_eq!(report.stage, stage);
    assert_eq!(report.message.as_ref(), expected_message);
}

/// One already published boundary, as a module transaction sees it.
///
/// WHY: the transaction reads published work through a borrowed view, never through the build
///      system's mutable store. Compiler tests build the view directly so they need no build-owned
///      store to stand up a published boundary.
pub(crate) struct PublishedBoundary {
    records: Vec<CompletedGeneratedFunction>,
    by_identity: FxHashMap<GeneratedFunctionIdentity, GeneratedFunctionId>,
}

impl PublishedBoundary {
    pub(crate) fn empty() -> Self {
        Self {
            records: Vec::new(),
            by_identity: FxHashMap::default(),
        }
    }

    pub(crate) fn with(identity: GeneratedFunctionIdentity, summary: PublicCallSummary) -> Self {
        let sidecar = test_sidecar(identity.clone(), summary.clone());
        Self::with_sidecar(identity, summary, sidecar)
    }

    pub(crate) fn with_sidecar(
        identity: GeneratedFunctionIdentity,
        summary: PublicCallSummary,
        sidecar: GeneratedFunctionSidecar,
    ) -> Self {
        let mut boundary = Self::empty();
        boundary
            .by_identity
            .insert(identity.clone(), GeneratedFunctionId::new(0));
        boundary.records.push(CompletedGeneratedFunction {
            identity,
            summary,
            sidecar,
        });
        boundary
    }

    pub(crate) fn view(&self) -> KnownGeneratedFunctions<'_> {
        KnownGeneratedFunctions::new(&self.records, &self.by_identity)
    }
}

pub(crate) fn module_origin() -> StableModuleOriginIdentity {
    StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("generated-tests"),
        "main".to_owned(),
        ModuleRootRole::Normal,
    )
}

pub(crate) fn generated_identity(name: &str) -> GeneratedFunctionIdentity {
    GeneratedFunctionIdentity::new(
        GeneratedDeclarationIdentity::ModulePrivate(ModulePrivateExecutableIdentity::new(
            module_origin(),
            "@entry.moth".to_owned(),
            ModulePrivateExecutableCategory::GenericFunction,
            name.to_owned(),
            None,
        )),
        Box::new([CanonicalTypeIdentity::Builtin(
            CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
        )]),
        Box::new([]),
    )
}

pub(crate) fn summary() -> PublicCallSummary {
    PublicCallSummary {
        parameters: Vec::new(),
        allocation_declaration: None,
        return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            success: Lane::Returning(Product::default()),
            ..Default::default()
        })),
        escapes_builtin_failure: false,
        uses_fast_semantics: false,
        may_trap: false,
        may_fail: false,
    }
}

pub(crate) fn test_module() -> Module {
    Module {
        executable: ModuleExecutable {
            hir: HirModule::new(),
            resource_table: ModuleResourceTable::new(),
            type_environment: TypeEnvironment::new(),
            borrow_analysis: BorrowCheckReport::default(),
            numeric_proofs:
                crate::compiler_frontend::analysis::numeric_proofs::NumericProofs::default(),
            path_table: Arc::new(PathInternerFork::empty().snapshot_table()),
        },
        link_facts: ModuleLinkFacts {
            external_package_registry: Arc::new(ExternalPackageRegistry::new()),
            external_import_candidates: Vec::new(),
            functions: HirModuleLinkFacts::default(),
        },
        metadata: ModuleCompilerMetadata {
            entry: None,
            doc_fragments: Vec::new(),
            materialisation_context: None,
        },
    }
}

pub(crate) fn test_sidecar(
    identity: GeneratedFunctionIdentity,
    summary: PublicCallSummary,
) -> GeneratedFunctionSidecar {
    let mut module = test_module();
    module.executable.hir.functions.push(HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: Vec::new(),
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            [],
            None,
        )),
    });
    module
        .executable
        .hir
        .function_ids_by_generated
        .insert(identity.clone(), FunctionId(0));
    module
        .executable
        .borrow_analysis
        .analysis
        .public_call_summaries
        .insert(FunctionId(0), summary);
    GeneratedFunctionSidecar::new(identity, module)
}

pub(crate) fn facts(name: &str) -> GeneratedRequestFacts {
    GeneratedRequestFacts {
        identity: generated_identity(name),
        display_name: name.to_owned(),
        call_span: None,
    }
}
