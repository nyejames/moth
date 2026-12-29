//! WHAT: regression coverage for build-owned entry/package resource liveness and package roots.
//! WHY: these tests exercise the real `ProjectCompilation` assembly path with closed semantic
//! interfaces and retained link facts, so broad module scans or missing nominal roots fail at the
//! exact handoff where they would otherwise widen or shrink the selected resource set.

use crate::build_system::build::{
    ProjectAssemblyError, ProjectCompilation, finalize_project_assembly_failure,
    validate_frontend_facade_boundaries,
};
use crate::build_system::create_project_modules::compiled_boundary::{
    CompiledGraphBoundary, CompiledSourcePackage, CompletedSourcePackageRegistry,
    ProjectFrontendCompilation,
};
use crate::build_system::create_project_modules::generated_store::BoundaryGeneratedFunctionStore;
use crate::build_system::create_project_modules::module_artifact_store::ModuleArtifactStore;
use crate::build_system::create_project_modules::module_identity::{
    ModuleId, ModuleIdentityRecord,
};
use crate::build_system::create_project_modules::project_module_graph::ProjectModuleGraph;
use crate::build_system::create_project_modules::resource_inputs::ResourceInputRegistry;
use crate::build_system::test_support::synthetic_source_root;
use crate::builder_surface::PackageOrigin;
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckReport;
use crate::compiler_frontend::analysis::numeric_proofs::NumericProofs;
use crate::compiler_frontend::builder_root_slots::{BuilderRootSlotName, ConstFragmentDestination};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::{
    BoundaryAccumulator, SuccessfulWarningBoundary, SuccessfulWarningPosition,
};
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::ProjectContextEscapeView;
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::freeze::InstallMode;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, DiagnosticCategory, DiagnosticSeverity, PreparedFailure,
    ProjectContextEscapeReason,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalPackageRegistry};
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, OwnedFoldedStringPiece, PublicFoldedValue,
};
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expression_store::HirValueRange;
use crate::compiler_frontend::hir::expressions::{HirExpression, HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::functions::{
    HirFunction, HirFunctionOrigin, HirFunctionReturnContract,
};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirNodeId, RegionId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::reachability::collect_module_function_link_facts;
use crate::compiler_frontend::hir::regions::HirRegion;
use crate::compiler_frontend::hir::statements::{HirStatement, HirStatementKind};
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::module_compilation::artefact::{
    EntryRootMetadata, ModuleCompilerMetadata, ModuleExecutable, ModuleLinkFacts,
    ResolvedConstFragment, ResolvedConstFragmentValue,
};
use crate::compiler_frontend::module_compilation::{
    CompiledModuleArtifact, Module, ModuleRootActivity,
};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOriginId,
};
use crate::compiler_frontend::public_call_summary::PublicCallParameterAccess;
use crate::compiler_frontend::public_interface::{
    PublicCallableReturnContract, PublicConstantSemantics, PublicCustomSemantics,
    PublicDeclarationRecord, PublicDeclarationSemantics, PublicFunctionCategory,
    PublicFunctionSemantics, PublicParameterTypeSlot, PublicReceiverMethodCategory,
    PublicReceiverMethodSemantics, PublicReturnTypeSlot, PublicSemanticInterface,
};
use crate::compiler_frontend::semantic_identity::{
    ExportBinding, ModulePrivateExecutableCategory, ModulePrivateExecutableIdentity,
    ModuleRootFiles, ModuleRootRole, OriginConstantId, OriginDeclarationId, OriginFunctionId,
    OriginTypeCategory, OriginTypeId, PublicExportRoute, StableModuleOriginIdentity,
    StablePackageIdentity,
};
use crate::compiler_frontend::source::SourceId;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::{
    SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity, SyntheticInterfaceProvenance,
};

fn assert_project_context_diagnostic(
    error: ProjectAssemblyError,
    expected_reason: ProjectContextEscapeReason,
) {
    let mut string_table = StringTable::new();
    let (failure, source) = error.into_prepared_failure(&mut string_table);
    let PreparedFailure::Diagnosed(batch) = failure else {
        panic!("project-context assembly failure should retain its prepared diagnostic batch");
    };
    let mut accumulator = BoundaryAccumulator::with_root_string_table(string_table);
    accumulator.append_prepared(batch, source.map(|source| (source, None)));
    let reports = accumulator
        .finish(InstallMode::Frozen)
        .expect("synthetic assembly diagnostic should freeze");
    assert_project_context_reports(&reports, expected_reason);
}

fn assert_project_context_reports(
    reports: &crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet,
    expected_reason: ProjectContextEscapeReason,
) {
    assert_eq!(reports.counts().errors, 1);
    assert_eq!(
        reports.iter().count(),
        1,
        "the frozen report set should contain exactly one record",
    );

    let errors = reports
        .iter_severity(DiagnosticSeverity::Error)
        .collect::<Vec<_>>();
    assert_eq!(errors.len(), 1);
    let diagnostic = errors[0].1;
    assert_eq!(diagnostic.category(), DiagnosticCategory::Rule);
    assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0086");
    let expected_reason_key = match expected_reason {
        ProjectContextEscapeReason::ExportedDeclaration => {
            "project_context_escape.exported_declaration"
        }
        ProjectContextEscapeReason::ReachableExecutable => {
            "project_context_escape.reachable_executable"
        }
    };
    assert_eq!(diagnostic.reason_key(), Some(expected_reason_key));
    let facts = diagnostic
        .family_view::<ProjectContextEscapeView>()
        .expect("project-context escape should retain typed rule facts");
    assert_eq!(facts.reason, expected_reason);
    assert!(
        matches!(diagnostic.primary_site(), SiteRef::Absent),
        "synthetic assembly fixtures have no authored source span",
    );
}
use std::path::PathBuf;
use std::sync::Arc;

fn resource(
    module_origin: &StableModuleOriginIdentity,
    logical_path: &str,
) -> StableResourceOriginId {
    StableResourceOriginId::module_owned(
        module_origin.clone(),
        PortableResourcePath::from_relative_logical_path(std::path::Path::new(&logical_path))
            .expect("synthetic resource path should be valid"),
    )
}

/// Build one retained module with exact HIR link facts and optional resource-bearing functions.
///
/// WHAT: models only the lanes consumed by entry/package assembly: function origins, cross-module
/// calls, executable resource uses, and compile-time fragments. WHY: source parsing would obscure
/// the ownership boundary under test and would not let the fixture provide a closed facade surface.
fn synthetic_module(
    entry_point: &str,
    functions: Vec<(
        OriginFunctionId,
        Vec<CallTarget>,
        Option<StableResourceOriginId>,
    )>,
    start_function: Option<FunctionId>,
    const_fragments: Vec<StableResourceOriginId>,
) -> Module {
    let mut resource_table = ModuleResourceTable::new();
    let function_rows = functions
        .into_iter()
        .map(|(origin, calls, resource_origin)| {
            let resource_id =
                resource_origin.map(|origin| resource_table.intern_origin(origin, None));
            (origin, calls, resource_id)
        })
        .collect::<Vec<_>>();

    let mut hir = HirModule::new();
    hir.regions = vec![HirRegion::lexical(RegionId(0), None)];
    for (index, (origin, calls, resource_id)) in function_rows.iter().enumerate() {
        let function_id = FunctionId(index as u32);
        let block_id = BlockId(index as u32);
        let mut statements = Vec::with_capacity(calls.len() + usize::from(resource_id.is_some()));
        for (statement_index, target) in calls.iter().cloned().enumerate() {
            statements.push(HirStatement {
                id: HirNodeId((index * 100 + statement_index + 1) as u32),
                kind: HirStatementKind::Call {
                    target,
                    args: HirValueRange::empty(),
                    results: Vec::new(),
                },
                span: None,
            });
        }
        if let Some(resource_id) = resource_id {
            let pieces = hir.expressions.append_string_pieces(&[
                crate::compiler_frontend::ast::const_values::store::ConstStringPiece::Resource(*resource_id, 0),
            ], None).expect("fixture string pieces fit");
            let value = hir
                .expressions
                .append_expression(HirExpression {
                    kind: HirExpressionKind::StructuralString { pieces },
                    ty: crate::compiler_frontend::datatypes::ids::builtin_type_ids::NONE,
                    value_kind: ValueKind::RValue,
                    region: RegionId(0),
                    span: None,
                })
                .expect("fixture expression fits");
            statements.push(HirStatement {
                id: HirNodeId((index * 100 + calls.len() + 1) as u32),
                kind: HirStatementKind::Expr(value),
                span: None,
            });
        }

        hir.blocks.push(HirBlock {
            id: block_id,
            region: RegionId(0),
            locals: Vec::new(),
            statements,
            terminator: HirTerminator::Return(HirValueRange::empty()),
        });
        hir.functions.push(HirFunction {
            id: function_id,
            entry: block_id,
            params: Vec::new(),
            return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        });
        hir.function_origins.insert(
            function_id,
            if Some(function_id) == start_function {
                HirFunctionOrigin::EntryStart
            } else {
                HirFunctionOrigin::Normal
            },
        );
        hir.function_ids_by_origin
            .insert(origin.clone(), function_id);
    }
    hir.expressions.freeze();
    hir.start_function = start_function;
    hir.function_provenance = hir
        .functions
        .iter()
        .map(|function| (function.id, SyntheticInterfaceProvenance::empty()))
        .collect();

    let function_link_facts = collect_module_function_link_facts(&hir)
        .expect("synthetic HIR should produce function link facts");
    Module {
        executable: ModuleExecutable {
            hir,
            resource_table,
            type_environment:
                crate::compiler_frontend::datatypes::environment::TypeEnvironment::new(),
            borrow_analysis: BorrowCheckReport::default(),
            numeric_proofs: NumericProofs::default(),
            path_table: Arc::new(PathInternerFork::empty().snapshot_table()),
        },
        link_facts: ModuleLinkFacts {
            external_package_registry: Arc::new(ExternalPackageRegistry::new()),
            external_import_candidates: Vec::new(),
            functions: function_link_facts,
        },
        metadata: ModuleCompilerMetadata {
            entry: start_function.map(|_| EntryRootMetadata {
                entry_point: PathBuf::from(entry_point),
                entry_source: SourceId::from_index(0),
                missing_required_slots: Vec::new(),
                const_top_level_fragments: const_fragments
                    .into_iter()
                    .enumerate()
                    .map(|(runtime_insertion_index, origin)| ResolvedConstFragment {
                        runtime_insertion_index,
                        destination: ConstFragmentDestination::Body,
                        span: None,
                        value: ResolvedConstFragmentValue::Text(OwnedFoldedString::Pieces(vec![
                            OwnedFoldedStringPiece::Resource(origin, 0),
                        ])),
                    })
                    .collect(),
                root_activity: ModuleRootActivity {
                    runtime_fragment_count: usize::from(!function_rows.is_empty()),
                },
            }),
            doc_fragments: Vec::new(),
            materialisation_context: None,
        },
    }
}

fn refresh_synthetic_function_link_facts(module: &mut Module) {
    module.link_facts.functions = collect_module_function_link_facts(&module.executable.hir)
        .expect("synthetic HIR should refresh function link facts");
}

fn empty_interface(module_origin: StableModuleOriginIdentity) -> PublicSemanticInterface {
    PublicSemanticInterface {
        module_origin,
        export_bindings: Vec::new(),
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    }
}

fn entry_artifact(module: Module) -> CompiledModuleArtifact {
    CompiledModuleArtifact {
        module,
        normal_interface: None,
        support_interface: None,
    }
}

fn artifact(module: Module, interface: PublicSemanticInterface) -> CompiledModuleArtifact {
    let mut artifact = CompiledModuleArtifact {
        module,
        normal_interface: None,
        support_interface: None,
    };
    match interface.module_origin.role() {
        ModuleRootRole::Normal => artifact.normal_interface = Some(interface),
        ModuleRootRole::Support => artifact.support_interface = Some(interface),
        ModuleRootRole::Entry
        | ModuleRootRole::Shared
        | ModuleRootRole::SyntheticProjectContext => {
            panic!("a compiled module fixture must publish a normal or support facade interface")
        }
    }
    artifact
}

fn boundary(
    graph: ProjectModuleGraph,
    artifacts: Vec<CompiledModuleArtifact>,
) -> CompiledGraphBoundary {
    let mut store = ModuleArtifactStore::new(artifacts.len());
    for (index, artifact) in artifacts.into_iter().enumerate() {
        store
            .publish_success(ModuleId::from_index(index), artifact)
            .expect("synthetic artifact should publish into its graph slot");
    }
    CompiledGraphBoundary {
        structure: graph,
        modules: store,
        generated: BoundaryGeneratedFunctionStore::default(),
        diagnosed: Vec::new(),
        blocked: Vec::new(),
        scheduling_cutoff: None,
    }
}

fn module_record(
    root_directory: &str,
    root_file: &str,
    role: ModuleRootRole,
    logical_module_path: &str,
    package: &StablePackageIdentity,
) -> ModuleIdentityRecord {
    let root_files = match role {
        ModuleRootRole::Normal => ModuleRootFiles::new(Some(PathBuf::from(root_file)), None, None),
        ModuleRootRole::Support => ModuleRootFiles::new(None, Some(PathBuf::from(root_file)), None),
        ModuleRootRole::Entry => ModuleRootFiles::new(None, None, Some(PathBuf::from(root_file))),
        ModuleRootRole::Shared => ModuleRootFiles::new(None, None, None),
        ModuleRootRole::SyntheticProjectContext => {
            panic!("a synthetic project context is not a filesystem module root")
        }
    };
    ModuleIdentityRecord::new(
        PathBuf::from(root_directory),
        root_files,
        PathBuf::from(logical_module_path),
        package,
    )
    .expect("synthetic module identity should be valid")
}

fn const_declaration(
    module_origin: &StableModuleOriginIdentity,
    name: &str,
    resource_origin: StableResourceOriginId,
) -> PublicDeclarationRecord {
    PublicDeclarationRecord {
        origin: OriginDeclarationId::Constant(OriginConstantId::new(
            module_origin.clone(),
            name.to_owned(),
        )),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Constant(PublicConstantSemantics {
            sites: Default::default(),
            type_identity: CanonicalTypeIdentity::string(),
            folded_value: PublicFoldedValue::String(OwnedFoldedString::Pieces(vec![
                OwnedFoldedStringPiece::Resource(resource_origin, 0),
            ])),
            template_sites: Vec::new(),
        }),
    }
}

fn exported_binding(
    facade_origin: &StableModuleOriginIdentity,
    public_name: &str,
    origin: OriginDeclarationId,
) -> ExportBinding {
    ExportBinding::new(
        facade_origin.clone(),
        PublicExportRoute::ROOT,
        public_name.to_owned(),
        origin,
    )
}

#[test]
fn package_facade_rejects_project_context_declaration_provenance() {
    let package = StablePackageIdentity::project_local("assembly-provenance-declaration");
    let facade_origin = StableModuleOriginIdentity::from_portable_path(
        package.clone(),
        "".to_owned(),
        ModuleRootRole::Support,
    );
    let declaration_origin = OriginConstantId::new(facade_origin.clone(), "config".to_owned());
    let declaration_resource = resource(&facade_origin, "assets/config.svg");
    let mut declaration = const_declaration(&facade_origin, "config", declaration_resource);
    declaration.synthetic_interface_provenance =
        SyntheticInterfaceProvenance::single(SyntheticInterfaceMemberIdentity::new(
            SyntheticInterfaceClass::ProjectContext,
            "project",
            "config",
        ));
    let mut facade_interface = empty_interface(facade_origin.clone());
    facade_interface.export_bindings = vec![exported_binding(
        &facade_origin,
        "config",
        OriginDeclarationId::Constant(declaration_origin),
    )];
    facade_interface.declarations = vec![declaration];

    let graph = ProjectModuleGraph::from_test_records(vec![module_record(
        "/synthetic/provenance-declaration",
        "/synthetic/provenance-declaration/@package.moth",
        ModuleRootRole::Support,
        "",
        &package,
    )]);
    let project_boundary = boundary(
        graph,
        vec![artifact(
            synthetic_module("@package.moth", Vec::new(), None, Vec::new()),
            facade_interface,
        )],
    );

    let frontend = ProjectFrontendCompilation::new(
        project_boundary,
        CompletedSourcePackageRegistry::new(),
        ResourceInputRegistry::new(),
        Vec::new(),
        synthetic_source_root(),
    )
    .expect("synthetic frontend should satisfy retained-boundary invariants");
    let check_error = validate_frontend_facade_boundaries(&frontend)
        .expect_err("check facade validation should reject ProjectContext provenance");
    assert_project_context_diagnostic(check_error, ProjectContextEscapeReason::ExportedDeclaration);

    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    {
        let (strings, mut sink) = warning_owner.compiler_parts_mut();
        let warning_name = strings.intern("pre-assembly-warning");
        let warning = names_declarations::unknown_value_name(warning_name, None)
            .with_severity(DiagnosticSeverity::Warning);
        let batch = PreparedDiagnosticBatch::capture_from_root_string_table(
            DiagnosticBag::from_diagnostics(vec![warning]),
            strings,
            None,
            || None,
        )
        .expect("staged warning should capture against the report owner's string table");
        sink.append(
            SuccessfulWarningBoundary::Project,
            SuccessfulWarningPosition::BaseModule(0),
            batch,
        );
    }
    let build_error = validate_frontend_facade_boundaries(&frontend)
        .expect_err("build facade validation should reject ProjectContext provenance");
    let reports = finalize_project_assembly_failure(build_error, warning_owner, None)
        .expect("diagnosed assembly failure should retain its report");
    assert_eq!(
        reports.counts().warnings,
        0,
        "success-only assembly failure must drop frontend warning drafts"
    );
    assert_project_context_reports(&reports, ProjectContextEscapeReason::ExportedDeclaration);
}

#[test]
fn source_package_facade_rejects_project_context_reachable_private_helper() {
    let package = StablePackageIdentity::source_package(PackageOrigin::ProjectLocal, "external");
    let root_origin = StableModuleOriginIdentity::from_portable_path(
        package.clone(),
        "external/@package.moth".to_owned(),
        ModuleRootRole::Normal,
    );
    let child_origin = StableModuleOriginIdentity::from_portable_path(
        package.clone(),
        "external/lib/@package.moth".to_owned(),
        ModuleRootRole::Support,
    );
    let exported_origin = OriginFunctionId::new_free(child_origin.clone(), "public".to_owned());
    let private_identity = ModulePrivateExecutableIdentity::new(
        child_origin.clone(),
        "@package.moth".to_owned(),
        ModulePrivateExecutableCategory::FreeFunction,
        "helper".to_owned(),
        None,
    );
    let helper_origin = OriginFunctionId::new_free(child_origin.clone(), "helper".to_owned());

    let mut child_module = synthetic_module(
        "external/lib/@package.moth",
        vec![
            (
                exported_origin.clone(),
                vec![CallTarget::ModulePrivate(private_identity.clone())],
                None,
            ),
            (helper_origin, Vec::new(), None),
        ],
        None,
        Vec::new(),
    );
    child_module
        .executable
        .hir
        .function_ids_by_private_origin
        .insert(private_identity, FunctionId(1));
    child_module.executable.hir.function_provenance.insert(
        FunctionId(1),
        SyntheticInterfaceProvenance::single(SyntheticInterfaceMemberIdentity::new(
            SyntheticInterfaceClass::ProjectContext,
            "project",
            "helper",
        )),
    );
    refresh_synthetic_function_link_facts(&mut child_module);

    let declaration = PublicDeclarationRecord {
        origin: OriginDeclarationId::Function(exported_origin.clone()),
        synthetic_interface_provenance: SyntheticInterfaceProvenance::empty(),
        semantics: PublicDeclarationSemantics::Function(PublicFunctionSemantics {
            constraints: Default::default(),
            evaluation: CallableEvaluation::Runtime,
            category: PublicFunctionCategory::ConcreteLocal,
            parameters: Vec::new(),
            return_contract: PublicCallableReturnContract::Returns {
                success: Vec::new(),
                error: None,
            },
        }),
    };
    let root_interface = PublicSemanticInterface {
        module_origin: root_origin.clone(),
        export_bindings: vec![exported_binding(
            &root_origin,
            "public",
            OriginDeclarationId::Function(exported_origin),
        )],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![declaration],
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };

    let package_graph = ProjectModuleGraph::from_test_records(vec![
        module_record(
            "/synthetic/external",
            "/synthetic/external/@package.moth",
            ModuleRootRole::Normal,
            "external/@package.moth",
            &package,
        ),
        module_record(
            "/synthetic/external/lib",
            "/synthetic/external/lib/@package.moth",
            ModuleRootRole::Support,
            "external/lib/@package.moth",
            &package,
        ),
    ]);
    let package_boundary = boundary(
        package_graph,
        vec![
            artifact(
                synthetic_module("external/@package.moth", Vec::new(), None, Vec::new()),
                root_interface,
            ),
            artifact(child_module, empty_interface(child_origin)),
        ],
    );
    let mut source_packages = CompletedSourcePackageRegistry::new();
    source_packages
        .publish(
            CompiledSourcePackage {
                package_identity: package,
                root_module_id: ModuleId::from_index(0),
                boundary: package_boundary,
            },
            &[],
        )
        .expect("source package should publish before external-facade validation");

    let result = ProjectCompilation::from_successful_boundaries(
        boundary(
            ProjectModuleGraph::from_standalone_roots(Vec::new()),
            Vec::new(),
        ),
        source_packages,
        ResourceInputRegistry::new(),
        synthetic_source_root(),
    );
    let error = match result {
        Ok(_) => panic!("source-package facade should reject ProjectContext helper provenance"),
        Err(error) => error,
    };
    assert_project_context_diagnostic(error, ProjectContextEscapeReason::ReachableExecutable);
}

#[test]
fn source_package_facade_rejects_project_context_public_declaration() {
    let package = StablePackageIdentity::source_package(PackageOrigin::ProjectLocal, "direct");
    let root_origin = StableModuleOriginIdentity::from_portable_path(
        package.clone(),
        "direct/@package.moth".to_owned(),
        ModuleRootRole::Normal,
    );
    let constant_origin = OriginConstantId::new(root_origin.clone(), "config".to_owned());
    let mut declaration = const_declaration(
        &root_origin,
        "config",
        resource(&root_origin, "assets/config.svg"),
    );
    declaration.synthetic_interface_provenance =
        SyntheticInterfaceProvenance::single(SyntheticInterfaceMemberIdentity::new(
            SyntheticInterfaceClass::ProjectContext,
            "project",
            "config",
        ));
    let root_interface = PublicSemanticInterface {
        module_origin: root_origin.clone(),
        export_bindings: vec![exported_binding(
            &root_origin,
            "config",
            OriginDeclarationId::Constant(constant_origin),
        )],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![declaration],
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };
    let package_graph = ProjectModuleGraph::from_test_records(vec![module_record(
        "/synthetic/direct",
        "/synthetic/direct/@package.moth",
        ModuleRootRole::Normal,
        "direct/@package.moth",
        &package,
    )]);
    let package_boundary = boundary(
        package_graph,
        vec![artifact(
            synthetic_module("direct/@package.moth", Vec::new(), None, Vec::new()),
            root_interface,
        )],
    );
    let mut source_packages = CompletedSourcePackageRegistry::new();
    source_packages
        .publish(
            CompiledSourcePackage {
                package_identity: package,
                root_module_id: ModuleId::from_index(0),
                boundary: package_boundary,
            },
            &[],
        )
        .expect("source package should publish before external-facade validation");

    let result = ProjectCompilation::from_successful_boundaries(
        boundary(
            ProjectModuleGraph::from_standalone_roots(Vec::new()),
            Vec::new(),
        ),
        source_packages,
        ResourceInputRegistry::new(),
        synthetic_source_root(),
    );
    let error = match result {
        Ok(_) => {
            panic!("source-package facade should reject ProjectContext declaration provenance")
        }
        Err(error) => error,
    };
    assert_project_context_diagnostic(error, ProjectContextEscapeReason::ExportedDeclaration);
}

#[test]
fn selected_entry_missing_a_required_destination_fails_assembly() {
    let origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("assembly-required-destination"),
        "src/@entry.moth".to_owned(),
        ModuleRootRole::Entry,
    );
    let start = OriginFunctionId::new_free(origin, "page_start".to_owned());
    let mut module = synthetic_module(
        "@entry.moth",
        vec![(start, Vec::new(), None)],
        Some(FunctionId(0)),
        Vec::new(),
    );
    module
        .metadata
        .entry
        .as_mut()
        .expect("fixture module represents an entry root")
        .missing_required_slots = vec![BuilderRootSlotName::new("title")];

    match crate::build_system::test_support::project_compilation_from_test_modules(vec![module]) {
        Err(ProjectAssemblyError::MissingRootSlots { slots, .. }) => {
            assert_eq!(slots, [BuilderRootSlotName::new("title")]);
        }
        Err(other) => panic!("expected a missing destination, found {other:?}"),
        Ok(_) => panic!("a required destination must be supplied by a selected entry"),
    }
}

#[test]
fn entry_union_keeps_entry_fragment_and_excludes_linked_module_fragment() {
    let project_package = StablePackageIdentity::project_local("assembly-entry-project");
    let provider_package =
        StablePackageIdentity::source_package(PackageOrigin::ProjectLocal, "provider");
    let page_origin = StableModuleOriginIdentity::from_portable_path(
        project_package.clone(),
        "src/@entry.moth".to_owned(),
        ModuleRootRole::Entry,
    );
    let provider_module_origin = StableModuleOriginIdentity::from_portable_path(
        provider_package.clone(),
        "provider/@mod.moth".to_owned(),
        ModuleRootRole::Normal,
    );
    let helper_origin =
        OriginFunctionId::new_free(provider_module_origin.clone(), "helper".to_owned());
    let entry_resource = resource(&page_origin, "assets/entry.svg");
    let linked_resource = resource(&provider_module_origin, "assets/linked.svg");

    let project_graph = ProjectModuleGraph::from_standalone_roots(vec![(
        page_origin.clone(),
        PathBuf::from("src/@entry.moth"),
    )]);
    let page_module = synthetic_module(
        "@entry.moth",
        vec![(
            OriginFunctionId::new_free(page_origin.clone(), "page_start".to_owned()),
            vec![CallTarget::CrossModule(helper_origin.clone())],
            None,
        )],
        Some(FunctionId(0)),
        vec![entry_resource.clone()],
    );
    let project_boundary = boundary(project_graph, vec![entry_artifact(page_module)]);

    let package_graph = ProjectModuleGraph::from_standalone_roots(vec![(
        provider_module_origin.clone(),
        PathBuf::from("provider/@mod.moth"),
    )]);
    let mut provider_module = synthetic_module(
        "provider/@mod.moth",
        vec![(helper_origin, Vec::new(), None)],
        Some(FunctionId(0)),
        vec![linked_resource],
    );
    // A dependency entry stays dormant, so what it omits is never required of the build.
    provider_module
        .metadata
        .entry
        .as_mut()
        .expect("fixture module represents an entry root")
        .missing_required_slots = vec![BuilderRootSlotName::new("title")];
    let provider_boundary = boundary(
        package_graph,
        vec![artifact(
            provider_module,
            empty_interface(provider_module_origin.clone()),
        )],
    );
    let mut source_packages = CompletedSourcePackageRegistry::new();
    source_packages
        .publish(
            CompiledSourcePackage {
                package_identity: provider_package,
                root_module_id: ModuleId::from_index(0),
                boundary: provider_boundary,
            },
            &[],
        )
        .expect("synthetic provider package should publish");

    let compilation = ProjectCompilation::from_successful_boundaries(
        project_boundary,
        source_packages,
        ResourceInputRegistry::new(),
        synthetic_source_root(),
    )
    .expect("synthetic entry boundaries should assemble");
    let entry = compilation
        .entries()
        .into_iter()
        .next()
        .expect("the active page should create one project entry");
    let entry_paths = entry
        .resource_union
        .iter()
        .map(|origin| origin.logical_path().as_str().to_owned())
        .collect::<Vec<_>>();

    assert!(
        entry_paths.iter().any(|path| path == "assets/entry.svg"),
        "entry-owned fragment resource should remain live: {entry_paths:?}"
    );
    assert!(
        !entry_paths.iter().any(|path| path == "assets/linked.svg"),
        "linked module const-fragment resource must not leak into entry union: {entry_paths:?}"
    );
}

#[test]
fn package_owner_lookup_registers_the_structural_shared_origin() {
    let package = StablePackageIdentity::project_local("shared-owner-map");
    let record = module_record(
        "/synthetic/shared-owner-map",
        "/synthetic/shared-owner-map/@package.moth",
        ModuleRootRole::Support,
        "",
        &package,
    );
    let shared_origin = record.shared_origin().clone();
    let stable_origin = record.stable_origin().clone();
    assert_ne!(
        shared_origin, stable_origin,
        "a support root and its shared helper origin must be distinct"
    );

    let graph = ProjectModuleGraph::from_test_records(vec![record]);
    let module_id = ModuleId::from_index(0);
    let project = boundary(
        graph,
        vec![artifact(
            synthetic_module("@package.moth", Vec::new(), None, Vec::new()),
            empty_interface(stable_origin.clone()),
        )],
    );

    let owners = super::super::build_module_owner_by_origin(
        &project,
        &CompletedSourcePackageRegistry::new(),
    )
    .expect("owner lookup should build");
    assert_eq!(
        owners.get(&shared_origin),
        Some(
            &crate::build_system::create_project_modules::compiled_boundary::CompiledModuleRef::Project(
                module_id
            )
        ),
        "a shared helper origin must resolve to its structural module owner"
    );
    assert_eq!(
        owners.get(&stable_origin),
        Some(
            &crate::build_system::create_project_modules::compiled_boundary::CompiledModuleRef::Project(
                module_id
            )
        ),
        "the support surface origin must resolve to the same structural module owner"
    );
}

#[test]
fn package_facade_rejects_project_context_reachable_private_helper() {
    let package = StablePackageIdentity::project_local("assembly-provenance-helper");
    let facade_origin = StableModuleOriginIdentity::from_portable_path(
        package.clone(),
        "".to_owned(),
        ModuleRootRole::Support,
    );
    let child_origin = StableModuleOriginIdentity::from_portable_path(
        package.clone(),
        "provider/@mod.moth".to_owned(),
        ModuleRootRole::Support,
    );
    let exported_origin = OriginFunctionId::new_free(child_origin.clone(), "exported".to_owned());
    let private_identity = ModulePrivateExecutableIdentity::new(
        child_origin.clone(),
        "@mod.moth".to_owned(),
        ModulePrivateExecutableCategory::FreeFunction,
        "helper".to_owned(),
        None,
    );
    let helper_origin = OriginFunctionId::new_free(child_origin.clone(), "helper".to_owned());

    let mut child_module = synthetic_module(
        "provider/@package.moth",
        vec![
            (
                exported_origin.clone(),
                vec![CallTarget::ModulePrivate(private_identity.clone())],
                None,
            ),
            (helper_origin, Vec::new(), None),
        ],
        None,
        Vec::new(),
    );
    child_module
        .executable
        .hir
        .function_ids_by_private_origin
        .insert(private_identity.clone(), FunctionId(1));
    child_module.executable.hir.function_provenance.insert(
        FunctionId(1),
        SyntheticInterfaceProvenance::single(SyntheticInterfaceMemberIdentity::new(
            SyntheticInterfaceClass::ProjectContext,
            "project",
            "helper",
        )),
    );
    refresh_synthetic_function_link_facts(&mut child_module);
    let declaration = PublicDeclarationRecord {
        origin: OriginDeclarationId::Function(exported_origin.clone()),
        synthetic_interface_provenance: SyntheticInterfaceProvenance::empty(),
        semantics: PublicDeclarationSemantics::Function(PublicFunctionSemantics {
            constraints: Default::default(),
            evaluation: CallableEvaluation::Runtime,
            category: PublicFunctionCategory::ConcreteLocal,
            parameters: Vec::new(),
            return_contract: PublicCallableReturnContract::Returns {
                success: Vec::new(),
                error: None,
            },
        }),
    };
    let mut facade_interface = empty_interface(facade_origin.clone());
    facade_interface.export_bindings = vec![exported_binding(
        &facade_origin,
        "exported",
        OriginDeclarationId::Function(exported_origin),
    )];
    facade_interface.declarations = vec![declaration];

    let graph = ProjectModuleGraph::from_test_records(vec![
        module_record(
            "/synthetic/provenance-helper",
            "/synthetic/provenance-helper/@package.moth",
            ModuleRootRole::Support,
            "",
            &package,
        ),
        module_record(
            "/synthetic/provenance-helper/provider",
            "/synthetic/provenance-helper/provider/@package.moth",
            ModuleRootRole::Support,
            "provider/@mod.moth",
            &package,
        ),
    ]);
    let project_boundary = boundary(
        graph,
        vec![
            artifact(
                synthetic_module("@package.moth", Vec::new(), None, Vec::new()),
                facade_interface,
            ),
            artifact(child_module, empty_interface(child_origin)),
        ],
    );

    let result = ProjectCompilation::from_successful_boundaries(
        project_boundary,
        CompletedSourcePackageRegistry::new(),
        ResourceInputRegistry::new(),
        synthetic_source_root(),
    );
    let error = match result {
        Ok(_) => panic!("project facade should reject ProjectContext helper provenance"),
        Err(error) => error,
    };
    assert_project_context_diagnostic(error, ProjectContextEscapeReason::ReachableExecutable);
}

#[test]
fn package_union_follows_facade_export_and_excludes_hidden_child_export() {
    let package = StablePackageIdentity::project_local("assembly-package-project");
    let facade_origin = StableModuleOriginIdentity::from_portable_path(
        package.clone(),
        "".to_owned(),
        ModuleRootRole::Support,
    );
    let child_origin = StableModuleOriginIdentity::from_portable_path(
        package.clone(),
        "provider/@mod.moth".to_owned(),
        ModuleRootRole::Support,
    );
    let exported_origin = OriginConstantId::new(child_origin.clone(), "A".to_owned());
    let hidden_origin = OriginConstantId::new(child_origin.clone(), "B".to_owned());
    let exported_resource = resource(&child_origin, "assets/a.svg");
    let hidden_resource = resource(&child_origin, "assets/b.svg");

    let facade_interface = PublicSemanticInterface {
        module_origin: facade_origin.clone(),
        export_bindings: vec![exported_binding(
            &facade_origin,
            "A",
            OriginDeclarationId::Constant(exported_origin.clone()),
        )],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![const_declaration(
            &child_origin,
            "A",
            exported_resource.clone(),
        )],
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };
    let child_interface = PublicSemanticInterface {
        module_origin: child_origin.clone(),
        export_bindings: vec![
            exported_binding(
                &child_origin,
                "A",
                OriginDeclarationId::Constant(exported_origin),
            ),
            exported_binding(
                &child_origin,
                "B",
                OriginDeclarationId::Constant(hidden_origin),
            ),
        ],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: vec![
            const_declaration(&child_origin, "A", exported_resource),
            const_declaration(&child_origin, "B", hidden_resource),
        ],
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };

    let graph = ProjectModuleGraph::from_test_records(vec![
        module_record(
            "/synthetic/project",
            "/synthetic/project/@package.moth",
            ModuleRootRole::Support,
            "",
            &package,
        ),
        module_record(
            "/synthetic/project/provider",
            "/synthetic/project/provider/@package.moth",
            ModuleRootRole::Support,
            "provider/@mod.moth",
            &package,
        ),
    ]);
    let project_boundary = boundary(
        graph,
        vec![
            artifact(
                synthetic_module("@package.moth", Vec::new(), None, Vec::new()),
                facade_interface,
            ),
            artifact(
                synthetic_module("provider/@package.moth", Vec::new(), None, Vec::new()),
                child_interface,
            ),
        ],
    );
    let compilation = ProjectCompilation::from_successful_boundaries(
        project_boundary,
        CompletedSourcePackageRegistry::new(),
        ResourceInputRegistry::new(),
        synthetic_source_root(),
    )
    .expect("synthetic package boundary should assemble");
    let assembly = compilation
        .package_assembly()
        .expect("facade should produce package assembly");
    assert!(matches!(
        assembly.facade_module_ref(),
        crate::build_system::create_project_modules::compiled_boundary::CompiledModuleRef::Project(
            _
        )
    ));
    assert_eq!(assembly.selected_modules().len(), 1);
    assert!(assembly.linked_modules().is_empty());
    assert_eq!(
        assembly
            .facade_reachability()
            .backend_selection()
            .function_count(),
        0
    );

    let paths = assembly
        .resource_union()
        .iter()
        .map(|origin| origin.logical_path().as_str().to_owned())
        .collect::<Vec<_>>();

    assert!(
        paths.iter().any(|path| path == "assets/a.svg"),
        "facade-reexported child resource should be selected: {paths:?}"
    );
    assert!(
        !paths.iter().any(|path| path == "assets/b.svg"),
        "child export hidden by the facade must remain absent: {paths:?}"
    );
}

#[test]
fn package_union_keeps_factory_only_receiver_body_and_default() {
    let package = StablePackageIdentity::project_local("assembly-nominal-project");
    let facade_origin = StableModuleOriginIdentity::from_portable_path(
        package.clone(),
        "".to_owned(),
        ModuleRootRole::Support,
    );
    let child_origin = StableModuleOriginIdentity::from_portable_path(
        package.clone(),
        "provider/@mod.moth".to_owned(),
        ModuleRootRole::Support,
    );
    let card_origin = OriginTypeId::new(
        child_origin.clone(),
        "Card".to_owned(),
        OriginTypeCategory::Custom,
    );
    let make_origin = OriginFunctionId::new_free(child_origin.clone(), "make".to_owned());
    let render_origin = OriginFunctionId::new_receiver(
        child_origin.clone(),
        "render".to_owned(),
        card_origin.clone(),
    );
    let card_resource = resource(&child_origin, "assets/card.svg");
    let default_resource = resource(&child_origin, "assets/default.svg");
    let field_resource = resource(&child_origin, "assets/field.svg");

    let card_declaration = PublicDeclarationRecord {
        origin: OriginDeclarationId::Type(card_origin.clone()),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Custom(PublicCustomSemantics {
            generic_parameters: Vec::new(),
            fields: vec![
                crate::compiler_frontend::public_interface::PublicFieldTypeSlot {
                    private: true,
                    default_sites: Default::default(),
                    binding_span: None,
                    name: "_icon".into(),
                    type_identity: CanonicalTypeIdentity::string(),
                    folded_default: Some(PublicFoldedValue::String(OwnedFoldedString::Pieces(
                        vec![OwnedFoldedStringPiece::Resource(field_resource.clone(), 0)],
                    ))),
                },
            ],
            variants: Vec::new(),
            unselected_method_sites: Box::new([]),
            receiver_methods: vec![PublicReceiverMethodSemantics {
                declaration_span: None,
                constraints: Default::default(),
                evaluation: CallableEvaluation::Runtime,
                method_origin: render_origin.clone(),
                category: PublicReceiverMethodCategory::ConcreteLocal,
                parameters: vec![PublicParameterTypeSlot {
                    default_sites: Default::default(),
                    name: Some("image".to_owned()),
                    type_identity: CanonicalTypeIdentity::string(),
                    access: PublicCallParameterAccess::Shared,
                    folded_default: Some(PublicFoldedValue::String(OwnedFoldedString::Pieces(
                        vec![OwnedFoldedStringPiece::Resource(
                            default_resource.clone(),
                            0,
                        )],
                    ))),
                    callback: None,
                }],
                return_contract: PublicCallableReturnContract::Returns {
                    success: vec![PublicReturnTypeSlot {
                        type_identity: CanonicalTypeIdentity::string(),
                    }],
                    error: None,
                },
            }],
        }),
    };
    let make_declaration = PublicDeclarationRecord {
        origin: OriginDeclarationId::Function(make_origin.clone()),
        synthetic_interface_provenance: Default::default(),
        semantics: PublicDeclarationSemantics::Function(PublicFunctionSemantics {
            constraints: Default::default(),
            evaluation: CallableEvaluation::Runtime,
            category: PublicFunctionCategory::ConcreteLocal,
            parameters: Vec::new(),
            return_contract: PublicCallableReturnContract::Returns {
                success: vec![PublicReturnTypeSlot {
                    type_identity: CanonicalTypeIdentity::SourceNominal(card_origin),
                }],
                error: None,
            },
        }),
    };
    let mut declarations = vec![card_declaration, make_declaration];
    declarations.sort_by(|left, right| left.origin.cmp(&right.origin));
    let facade_interface = PublicSemanticInterface {
        module_origin: facade_origin.clone(),
        export_bindings: vec![exported_binding(
            &facade_origin,
            "make",
            OriginDeclarationId::Function(make_origin.clone()),
        )],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations,
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };

    let graph = ProjectModuleGraph::from_test_records(vec![
        module_record(
            "/synthetic/nominal",
            "/synthetic/nominal/@package.moth",
            ModuleRootRole::Support,
            "",
            &package,
        ),
        module_record(
            "/synthetic/nominal/provider",
            "/synthetic/nominal/provider/@package.moth",
            ModuleRootRole::Support,
            "provider/@mod.moth",
            &package,
        ),
    ]);
    let child_module = synthetic_module(
        "provider/@package.moth",
        vec![
            (make_origin, Vec::new(), None),
            (render_origin, Vec::new(), Some(card_resource.clone())),
        ],
        None,
        Vec::new(),
    );
    let project_boundary = boundary(
        graph,
        vec![
            artifact(
                synthetic_module("@package.moth", Vec::new(), None, Vec::new()),
                facade_interface,
            ),
            artifact(child_module, empty_interface(child_origin)),
        ],
    );
    let compilation = ProjectCompilation::from_successful_boundaries(
        project_boundary,
        CompletedSourcePackageRegistry::new(),
        ResourceInputRegistry::new(),
        synthetic_source_root(),
    )
    .expect("synthetic nominal package should assemble");
    let assembly = compilation
        .package_assembly()
        .expect("facade should produce package assembly");
    assert!(matches!(
        assembly.facade_module_ref(),
        crate::build_system::create_project_modules::compiled_boundary::CompiledModuleRef::Project(
            _
        )
    ));
    assert_eq!(assembly.selected_modules().len(), 1);
    assert_eq!(assembly.linked_modules().len(), 1);
    assert_eq!(
        assembly
            .facade_reachability()
            .backend_selection()
            .function_count(),
        0
    );

    assert_eq!(
        assembly.resource_union().origins(),
        &[field_resource, default_resource, card_resource],
        "the factory's result exposes its selected method and parameter default"
    );
}

#[test]
fn package_union_keeps_private_storage_but_only_reached_receiver_work() {
    use super::successful_compilation_value;
    use crate::build_system::create_project_modules::compile_project_frontend;
    use crate::builder_surface::BuilderSurface;
    use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
    use crate::projects::settings::Config;
    use std::fs;

    let temporary_directory = tempfile::tempdir().expect("create paired facade fixture");
    let root = temporary_directory.path();
    fs::create_dir(root.join("assets")).expect("create asset directory");
    for name in [
        "stored",
        "exposed-default",
        "call-default",
        "called",
        "normal-default",
        "normal-body",
    ] {
        fs::write(root.join(format!("assets/{name}.svg")), "<svg/>").expect("write fixture asset");
    }

    for (name, source) in [
        ("@config.moth", "[in project_name:counter]\n"),
        ("@entry.moth", "[:entry]\n"),
        (
            "@mod.moth",
            "$export\n@model State\n\n$export\nState.preview, State.decorate\n",
        ),
        (
            "@package.moth",
            "$export\n@model Counter, make_counter\n\n$export\nCounter.show\n",
        ),
        (
            "model.moth",
            "\
State = (icon String = [:[@assets/stored.svg]])
Counter = (_state State)

make_counter {
    -> Counter
:
    return Counter(State(icon = \"local\"))
}

show {
    this Counter, prefix String = [:[@assets/exposed-default.svg]] -> String
:
    return [:[prefix] [this._state.preview()]]
}

preview {
    this State, caption String = [:[@assets/call-default.svg]] -> String
:
    return [:[caption] [this.icon] [@assets/called.svg]]
}

decorate {
    this State, caption String = [:[@assets/normal-default.svg]] -> String
:
    return [:[caption] [this.icon] [@assets/normal-body.svg]]
}
",
        ),
    ] {
        fs::write(root.join(name), source).expect("write fixture source");
    }

    let frontend = successful_compilation_value(compile_project_frontend(
        &mut Config::new(root.to_path_buf()),
        None,
        &StyleDirectiveRegistry::built_ins(),
        &mut BuilderSurface::with_mandatory_core(),
        &mut BoundaryAccumulator::with_root_string_table(StringTable::new()),
    ));
    let compilation = ProjectCompilation::from_frontend(frontend).expect("assemble paired facade");
    let assembly = compilation
        .package_assembly()
        .expect("support facade is published");
    let mut paths: Vec<_> = assembly
        .resource_union()
        .iter()
        .map(|origin| origin.logical_path().as_str())
        .collect();
    paths.sort_unstable();
    assert_eq!(
        paths,
        [
            "assets/call-default.svg",
            "assets/called.svg",
            "assets/exposed-default.svg",
            "assets/stored.svg",
        ],
        "storage keeps field defaults and the real call keeps its resources; the unused normal method is not a root"
    );
}

/// Regression: a compile-time facade export owns no runtime work.
///
/// WHAT: compiles a real project whose package facade exports `tally #{-> I32: ...}` and records the
///       facade's backend function roots during the real assembly path.
/// WHY: facade root planning used to root every exported function, so a compile-time declaration
///      was selected as executable and package assembly failed with a compiler bug.
#[test]
fn a_compile_time_facade_export_assembles_without_an_executable_root() {
    use crate::build_system::BuildProfile;
    use crate::build_system::backend_build_context::BackendBuildContext;
    use crate::build_system::build::{
        BackendBuilder, BackendInvocationFailure, Project, build_project,
    };
    use crate::builder_surface::BuilderSurface;
    use crate::compiler_frontend::Flag;
    use crate::compiler_frontend::build_config::BuildConfigInputSet;
    use crate::compiler_frontend::compiler_messages::DiagnosticDiscoveryStops;
    use crate::compiler_frontend::compiler_messages::compiler_errors::CompilationOutcome;
    use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
    use crate::projects::settings::{Config, ProjectConfigError};
    use std::cell::Cell;
    use std::convert::Infallible;
    use std::fs;

    struct RecordingBuilder {
        facade_function_roots: Cell<Option<usize>>,
    }

    impl BackendBuilder for RecordingBuilder {
        type Error = Infallible;

        fn frontend_surface(&self) -> BuilderSurface {
            HtmlProjectBuilder::new().frontend_surface()
        }

        fn validate_project_config(
            &self,
            config: &Config,
            strings: &mut DiagnosticStringBuilder<'_>,
        ) -> Result<(), ProjectConfigError> {
            HtmlProjectBuilder::new().validate_project_config(config, strings)
        }

        fn build_backend(
            &self,
            compilation: ProjectCompilation,
            config: &Config,
            build_profile: BuildProfile,
            flags: &[Flag],
            context: &mut BackendBuildContext<'_>,
        ) -> Result<Project, BackendInvocationFailure<Infallible>> {
            let assembly = compilation
                .package_assembly()
                .expect("a package facade with a compile-time export should assemble");
            self.facade_function_roots.set(Some(
                assembly
                    .facade_reachability()
                    .backend_selection()
                    .function_count(),
            ));
            HtmlProjectBuilder::new().build_backend(
                compilation,
                config,
                build_profile,
                flags,
                context,
            )
        }
    }

    let temp = tempfile::tempdir().expect("should create project directory");
    let root = temp.path();
    fs::write(
        root.join("@config.moth"),
        "[in project_name:const_export]\n",
    )
    .expect("should write config");
    fs::write(
        root.join("@entry.moth"),
        "value #= \"page\"\n$runtime\n[:[value]]\n",
    )
    .expect("should write the page");
    fs::write(
        root.join("@package.moth"),
        "$export\ntally #{  -> I32:\n    return 7\n}\n",
    )
    .expect("should write the package facade");

    let builder = RecordingBuilder {
        facade_function_roots: Cell::new(None),
    };
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let build = build_project(
        &builder,
        root.to_str().expect("temporary path should be UTF-8"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .expect("the test builder cannot fail its own build step");

    match build {
        Ok(CompilationOutcome::Success { .. }) => {}
        Ok(CompilationOutcome::Diagnosed(reports)) => {
            panic!("a compile-time facade export must compile, got diagnostics: {reports:?}")
        }
        Err(errors) => panic!("a compile-time facade export must compile: {errors:?}"),
    }
    assert_eq!(
        builder.facade_function_roots.get(),
        Some(0),
        "a compile-time facade export must not become an executable root"
    );
}

#[test]
fn package_facade_rejects_private_project_context_through_const_generic_and_reexport() {
    use crate::build_system::build::build_project;
    use crate::compiler_frontend::build_config::BuildConfigInputSet;
    use crate::compiler_frontend::compiler_messages::DiagnosticDiscoveryStops;
    use crate::compiler_frontend::compiler_messages::compiler_errors::CompilationOutcome;
    use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
    use std::fs;

    let check_case = |label: &str, helper: &str, package: &str, entry: &str| {
        let temp = tempfile::tempdir().expect("should create temp project");
        let root = temp.path();
        let pkg = root.join("packages/renderer/2027.2");
        fs::create_dir_all(&pkg).expect("should create package dir");
        fs::write(
            root.join("@config.moth"),
            "@renderer::2027.2\n\n[in project_name:app]\n[in package_libraries, [\"packages\"]]\n",
        )
        .expect("should write app config");
        fs::write(
            pkg.join("@config.moth"),
            "[in project_name:renderer]\n[in version:2027.2]\n",
        )
        .expect("should write package config");
        fs::write(pkg.join("helper.moth"), helper).expect("should write helper");
        fs::write(pkg.join("@package.moth"), package).expect("should write package facade");
        fs::write(root.join("@entry.moth"), entry).expect("should write entry");

        let builder = HtmlProjectBuilder::new();
        let mut stops = DiagnosticDiscoveryStops::NONE;
        build_project(
            &builder,
            root.to_str().expect("UTF-8 path"),
            &[],
            &BuildConfigInputSet::new(),
            &mut stops,
        )
        .expect(label)
    };

    // Indirect const export (unused and used), re-export, generic calling const helper,
    // generic calling runtime helper, and ordinary runtime control must all reject MOTH-RULE-0086.
    for (label, helper, package, entry) in [
        (
            "indirect const helper used",
            "@project name\nvalue #{-> String: return name}\n",
            "@helper value\n$export\nrendered #{-> String: return value()}\n",
            "@renderer rendered\n[:DONOR=[rendered()]]\n",
        ),
        (
            "omitted private payload default in an unused const helper",
            "@project name\nvalue #{-> String:\n    item = Item::Full()\n    return if item {\n        case Full |_text as text|: then text\n    }\n}\nItem = (: Full = (_text String = name))\n",
            "$export\n@helper value\n",
            "[:OK]\n",
        ),
        (
            "unused hidden representation default",
            "@project name\nState = (text String = name)\nCounter = (_state State)\n",
            "$export\n@helper Counter\n",
            "[:OK]\n",
        ),
        (
            "indirect const helper unused",
            "@project name\nvalue #{-> String: return name}\n",
            "@helper value\n$export\nrendered #{-> String: return value()}\n",
            "[:OK]\n",
        ),
        (
            "re-exported const helper",
            "@project name\nvalue #{-> String: return name}\n",
            "$export\n@helper value\n",
            "@renderer value\n[:[value()]]\n",
        ),
        (
            "generic calling const helper",
            "@project name\nvalue #{-> String: return name}\n",
            "@helper value\nT = {}\n$export\nrendered {x T -> String: return value()}\n",
            "@renderer rendered\nio.line([:[rendered(1)]])\n",
        ),
        (
            "generic calling runtime helper",
            "@project name\nvalue {-> String: return name}\n",
            "@helper value\nT = {}\n$export\nrendered {x T -> String: return value()}\n",
            "@renderer rendered\nio.line([:[rendered(1)]])\n",
        ),
        (
            "generic forming a closure over a runtime helper",
            "@project name\nvalue {-> String: return name}\n",
            "@helper value\npick {make {must NOT_FAIL, -> String} -> String: return make()}\nT = {}\n$export\nrendered {x T -> String: return pick({: return value()})}\n",
            "@renderer rendered\nio.line([:[rendered(1)]])\n",
        ),
        (
            "ordinary runtime control",
            "@project name\nvalue {-> String: return name}\n",
            "@helper value\n$export\nrendered {-> String: return value()}\n",
            "@renderer rendered\nio.line([:[rendered()]])\n",
        ),
    ] {
        let outcome = check_case(label, helper, package, entry);
        let Ok(CompilationOutcome::Diagnosed(reports)) = outcome else {
            panic!("{label}: expected MOTH-RULE-0086 diagnostic");
        };
        let has_rule_0086 = reports
            .iter_severity(DiagnosticSeverity::Error)
            .any(|(_, view)| view.descriptor().code == "MOTH-RULE-0086");
        assert!(has_rule_0086, "{label}: expected MOTH-RULE-0086");
    }

    // Legal private unreferenced helper + independent exported callable stay accepted.
    let legal = check_case(
        "legal private helper",
        "@project name\nvalue #{-> String: return name}\n",
        "$export\nok #{-> String: return \"SAFE\"}\n",
        "@renderer ok\n[:[ok()]]\n",
    );
    assert!(
        matches!(legal, Ok(CompilationOutcome::Success { .. })),
        "private unreferenced helper must remain legal"
    );

    // Edit -> break -> preserve last good output -> recover cycle.
    let temp = tempfile::tempdir().expect("should create temp project");
    let root = temp.path();
    let pkg = root.join("packages/renderer/2027.2");
    fs::create_dir_all(&pkg).expect("should create package dir");
    fs::write(
        root.join("@config.moth"),
        "@renderer::2027.2\n\n[in project_name:app]\n[in package_libraries, [\"packages\"]]\n",
    )
    .expect("should write app config");
    fs::write(
        pkg.join("@config.moth"),
        "[in project_name:renderer]\n[in version:2027.2]\n",
    )
    .expect("should write package config");
    fs::write(
        pkg.join("helper.moth"),
        "value #{-> String: return \"SAFE\"}\n",
    )
    .expect("should write safe helper");
    fs::write(
        pkg.join("@package.moth"),
        "@helper value\n$export\nrendered #{-> String: return value()}\n",
    )
    .expect("should write package facade");
    fs::write(
        root.join("@entry.moth"),
        "@renderer rendered\n[:R=[rendered()]]\n",
    )
    .expect("should write entry");
    let builder = HtmlProjectBuilder::new();
    let mut stops = DiagnosticDiscoveryStops::NONE;
    let first = build_project(
        &builder,
        root.to_str().expect("UTF-8 path"),
        &[],
        &BuildConfigInputSet::new(),
        &mut stops,
    )
    .expect("first build");
    let Ok(CompilationOutcome::Success { value, .. }) = first else {
        panic!("expected first build to succeed");
    };
    let good = value
        .project
        .output_files
        .iter()
        .find(|file| file.relative_output_path().ends_with("index.html"))
        .and_then(|file| match file.file_kind() {
            crate::build_system::build::FileKind::Html(html) => Some(html.as_str()),
            _ => None,
        })
        .expect("read good HTML");
    assert!(good.contains("R=SAFE"));

    // Break helper to read @project name.
    fs::write(
        pkg.join("helper.moth"),
        "@project name\nvalue #{-> String: return name}\n",
    )
    .expect("break helper");
    let broken = build_project(
        &builder,
        root.to_str().expect("UTF-8 path"),
        &[],
        &BuildConfigInputSet::new(),
        &mut stops,
    )
    .expect("broken build");
    let Ok(CompilationOutcome::Diagnosed(reports)) = broken else {
        panic!("expected the broken helper to be diagnosed");
    };
    let codes: Vec<_> = reports
        .iter_severity(DiagnosticSeverity::Error)
        .map(|(_, view)| view.descriptor().code)
        .collect();
    assert_eq!(codes, ["MOTH-RULE-0086"]);

    // Recover helper.
    fs::write(
        pkg.join("helper.moth"),
        "value #{-> String: return \"FIXED\"}\n",
    )
    .expect("recover helper");
    let recovered = build_project(
        &builder,
        root.to_str().expect("UTF-8 path"),
        &[],
        &BuildConfigInputSet::new(),
        &mut stops,
    )
    .expect("recovered build");
    let Ok(CompilationOutcome::Success { value, .. }) = recovered else {
        panic!("expected recovered build to succeed");
    };
    let recovered_html = value
        .project
        .output_files
        .iter()
        .find(|file| file.relative_output_path().ends_with("index.html"))
        .and_then(|file| match file.file_kind() {
            crate::build_system::build::FileKind::Html(html) => Some(html.as_str()),
            _ => None,
        })
        .expect("read recovered HTML");
    assert!(recovered_html.contains("R=FIXED"));
}

#[test]
fn imported_and_generic_nonreturning_callees_reject_caller_borrow_conflict() {
    use crate::build_system::build::build_project;
    use crate::compiler_frontend::build_config::BuildConfigInputSet;
    use crate::compiler_frontend::compiler_messages::DiagnosticDiscoveryStops;
    use crate::compiler_frontend::compiler_messages::compiler_errors::CompilationOutcome;
    use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
    use std::fs;

    let builder = HtmlProjectBuilder::new();
    for (name, dep_source, entry_source) in [
        (
            "imported",
            Some("$export\nload {-> I32: assert(false, \"pending\")}\n"),
            "@dep load\nn = load()\nitems ~= [1]\nview = items\n~items.push(n)\nio.line([:[view.length()]])\n",
        ),
        (
            "generic",
            None,
            "load {-> I32: assert(false, \"pending\")}\nT = {}\ncheck {x T -> I32:\n n = load()\n items ~= [1]\n view = items\n ~items.push(n)\n return view.length()\n}\nio.line([:[check(1)]])\n",
        ),
    ] {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path();
        if let Some(dep_source) = dep_source {
            let dep = root.join("dep");
            fs::create_dir_all(&dep).expect("dep dir");
            fs::write(dep.join("@mod.moth"), dep_source).expect("dep module");
        }
        fs::write(root.join("@config.moth"), "[in project_name:app]\n").expect("config");
        fs::write(root.join("@entry.moth"), entry_source).expect("entry");
        let mut stops = DiagnosticDiscoveryStops::NONE;
        let outcome = build_project(
            &builder,
            root.to_str().expect("UTF-8 path"),
            &[],
            &BuildConfigInputSet::new(),
            &mut stops,
        )
        .expect("build should return compilation outcome");
        let Ok(CompilationOutcome::Diagnosed(reports)) = outcome else {
            panic!("{name}: expected MOTH-BORROW-0007 diagnostic");
        };
        let codes: Vec<_> = reports
            .iter_severity(DiagnosticSeverity::Error)
            .map(|(_, view)| view.descriptor().code)
            .collect();
        assert_eq!(codes, vec!["MOTH-BORROW-0007"], "{name}");
    }
}
