//! Focused invariant tests for the compiled `Module` lane container.

use crate::build_system::build::{ProjectAssemblyError, ProjectCompilation};
use crate::build_system::create_project_modules::compiled_boundary::{
    BlockedModule, BlockedProvider, CompiledGraphBoundary, CompiledSourcePackage,
    CompletedSourcePackageRegistry, DiagnosedModule, ProjectFrontendCompilation, SchedulingCutoff,
};
use crate::build_system::create_project_modules::generated_store::BoundaryGeneratedFunctionStore;
use crate::build_system::create_project_modules::module_artifact_store::{
    ModuleArtifactStore, ProviderSlot,
};
use crate::build_system::create_project_modules::module_identity::ModuleId;
use crate::build_system::create_project_modules::project_module_graph::ProjectModuleGraph;
use crate::build_system::create_project_modules::resource_inputs::ResourceInputRegistry;
use crate::build_system::create_project_modules::seed_completed_package_materialisations;
use crate::build_system::test_support::synthetic_source_root;
use crate::builder_surface::PackageOrigin;
use crate::builder_surface::external_import_providers::provider::RuntimeAssetIdentity;
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckReport;
use crate::compiler_frontend::analysis::numeric_proofs::NumericProofs;
use crate::compiler_frontend::ast::generic_functions::ModuleMaterialisationContext;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::CompilationOutcome;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::compiler_bug::CompilerBugReport;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::{
    BoundaryAccumulator, SuccessfulWarningBoundary, SuccessfulWarningPosition,
    SuccessfulWarningSink,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations::UnknownValueNameView;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, DiagnosticDraft, DiagnosticSeverity,
};
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids::NONE;
use crate::compiler_frontend::external_packages::{
    CallTarget, ExternalFunctionId, ExternalPackageId, ExternalPackageRegistry,
};
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expression_store::HirValueRange;
use crate::compiler_frontend::hir::expressions::{
    HirExpression, HirExpressionKind, HirVariantCarrier, HirVariantField, ValueKind,
};
use crate::compiler_frontend::hir::functions::{
    HirFunction, HirFunctionOrigin, HirFunctionReturnContract,
};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirNodeId, RegionId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::reachability::{
    collect_module_function_link_facts, collect_reachability_from_function_link_facts,
};
use crate::compiler_frontend::hir::regions::HirRegion;
use crate::compiler_frontend::hir::statements::{HirStatement, HirStatementKind};
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::module_compilation::artefact::{
    EntryRootMetadata, ModuleCompilerMetadata, ModuleExecutable, ModuleLinkFacts,
};
use crate::compiler_frontend::module_compilation::generated::test_fixtures::generated_identity;
use crate::compiler_frontend::module_compilation::{
    CompiledModuleArtifact, CompletedGeneratedFunction, GeneratedFunctionSidecar, Module,
    ModuleExternalImport, ModuleRootActivity,
};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableProviderResourceOwnerId, StableResourceOriginId,
    StableResourceOwnerId,
};
use crate::compiler_frontend::public_call_summary::typed::{
    TypedCallAllocationFacts,
    lane::{Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{
    FunctionReturnAliasSummary, PublicCallSummary,
};
use crate::compiler_frontend::public_interface::PublicSemanticInterface;
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, GeneratedFunctionIdentity, ModulePrivateExecutableCategory,
    ModulePrivateExecutableIdentity, ModuleRootRole, OriginFunctionId, StableModuleOriginIdentity,
    StablePackageIdentity,
};
use crate::compiler_frontend::source::SourceId;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

use std::path::PathBuf;
use std::sync::Arc;

/// Build one JS runtime asset fixture whose origin carries a stable provider owner.
fn fixture_lane_js_runtime_asset(canonical_source_path: PathBuf) -> RuntimeAssetIdentity {
    let owner = StableResourceOwnerId::Provider(StableProviderResourceOwnerId::new(
        "html-js",
        StablePackageIdentity::binding(PackageOrigin::ProjectLocal, "@test/lane"),
    ));

    RuntimeAssetIdentity {
        origin: StableResourceOriginId::new(
            owner,
            PortableResourcePath::from_relative_logical_path(std::path::Path::new(
                "_moth/js/lane.js",
            ))
            .expect("lane fixture asset logical path should be valid"),
        ),
        canonical_source_path,
        package_set_membership:
            crate::builder_surface::package_metadata::PackageSetMembership::Ordinary,
        asset_kind: "js".to_owned(),
        wasm: None,
        source_domain: None,
        source_span: None,
    }
}

/// Build the smallest valid HIR module with one compiler-owned entry start function.
///
/// WHAT: records the entry by `start_function` identity only, matching lowered modules.
/// WHY: the implicit entry has no callable name path, so fixtures must not model one; tests that
///      need a named HIR function bind the carrier explicitly.
fn minimal_hir_module() -> HirModule {
    let mut module = HirModule::new();
    module.regions = vec![HirRegion::lexical(RegionId(0), None)];
    module.blocks = vec![HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    }];
    module.functions = vec![HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            [],
            None,
        )),
    }];
    module.start_function = Some(FunctionId(0));
    module
        .function_origins
        .insert(FunctionId(0), HirFunctionOrigin::EntryStart);
    module
        .function_provenance
        .insert(FunctionId(0), Default::default());
    module
}

#[test]
fn remap_string_ids_routes_hir_and_link_fact_names_through_their_lanes() {
    // WHAT: a module remaps executable HIR names and link-fact payload names while
    //       source-less provenance stays absent.
    // WHY: module-local link facts feed later target diagnostics after build-table merging, so
    //      their owned StringIds must not retain worker-local values.

    let mut local_string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let bound_function_name = path_fork
        .try_intern_portable_path("start_entry", &mut local_string_table)
        .expect("test path fits");

    let option_value_name = local_string_table.intern("value");
    let mut hir_module = minimal_hir_module();
    // The implicit entry carries no name path; this fixture binds one explicitly because the
    // string-id remap lane needs a named HIR function to exercise.
    hir_module
        .side_table
        .bind_function_name(FunctionId(0), bound_function_name);
    let payload = hir_module
        .expressions
        .append_expression(HirExpression {
            kind: HirExpressionKind::FixedScalar(
                FixedScalarValue::signed(FixedScalar::I32, 7).expect("fixture payload fits I32"),
            ),
            ty: NONE,
            value_kind: ValueKind::Const,
            region: RegionId(0),
            span: None,
        })
        .expect("fixture expression fits");
    let fields = hir_module
        .expressions
        .append_variant_fields(
            &[HirVariantField {
                name: Some(option_value_name),
                value: payload,
            }],
            None,
        )
        .expect("fixture fields fit");
    let variant = hir_module
        .expressions
        .append_expression(HirExpression {
            kind: HirExpressionKind::VariantConstruct {
                carrier: HirVariantCarrier::Option,
                variant_index: 1,
                fields,
            },
            ty: NONE,
            value_kind: ValueKind::RValue,
            region: RegionId(0),
            span: None,
        })
        .expect("fixture expression fits");
    hir_module.blocks[0].statements.push(HirStatement {
        id: HirNodeId(1),
        kind: HirStatementKind::Expr(variant),
        span: None,
    });
    let empty_map_entries = hir_module
        .expressions
        .append_map_entries(&[], None)
        .unwrap();
    let map = hir_module
        .expressions
        .append_expression(HirExpression {
            kind: HirExpressionKind::MapLiteral(empty_map_entries),
            ty: NONE,
            value_kind: ValueKind::RValue,
            region: RegionId(0),
            span: None,
        })
        .expect("fixture expression fits");
    hir_module.blocks[0].statements.push(HirStatement {
        id: HirNodeId(2),
        kind: HirStatementKind::Expr(map),
        span: None,
    });

    // Seed the merged table so the local "start_entry" id shifts during merge, proving the remap
    // is actually applied rather than being an identity no-op.
    let mut merged_string_table = StringTable::new();
    merged_string_table.intern("prefix");
    let remap = merged_string_table.merge_from(&local_string_table);
    assert!(
        !remap.is_identity(),
        "test remap must shift the local string id"
    );
    let mut path_table = path_fork.snapshot_table();
    path_table.remap_string_ids(&remap);

    let asset_path = PathBuf::from("assets/drawing.js");
    let function_link_facts = collect_module_function_link_facts(&hir_module)
        .expect("test HIR should produce function link facts");
    let link_facts = ModuleLinkFacts {
        external_package_registry: Arc::new(ExternalPackageRegistry::new()),
        external_import_candidates: vec![ModuleExternalImport {
            package_id: ExternalPackageId(11),
            runtime_asset: Some(fixture_lane_js_runtime_asset(asset_path.clone())),
            required_runtime_imports: vec![],
        }],
        functions: function_link_facts,
    };

    let entry_point = PathBuf::from("src/@entry.moth");
    hir_module.expressions.freeze();
    let mut module = Module {
        executable: ModuleExecutable {
            hir: hir_module,
            resource_table: ModuleResourceTable::new(),
            type_environment: TypeEnvironment::new(),
            borrow_analysis: BorrowCheckReport::default(),
            numeric_proofs: NumericProofs::default(),
            path_table: Arc::new(path_table),
        },
        link_facts,
        metadata: ModuleCompilerMetadata {
            entry: Some(EntryRootMetadata {
                entry_point: entry_point.clone(),
                entry_source: SourceId::from_index(0),
                const_top_level_fragments: vec![],
                missing_required_slots: Vec::new(),
                root_activity: ModuleRootActivity::default(),
            }),
            doc_fragments: vec![],
            materialisation_context: None,
        },
    };
    module.remap_string_ids(&remap);

    let resolved_name = module
        .executable
        .hir
        .side_table
        .function_name_path(FunctionId(0))
        .expect("bound HIR function name should still resolve");
    let resolved_name = module
        .executable
        .path_table
        .component(resolved_name)
        .map(|id| merged_string_table.resolve(id));
    assert_eq!(resolved_name, Some("start_entry"));

    let statement = &module.executable.hir.blocks[0].statements[0];
    assert_eq!(
        statement.span, None,
        "synthetic executable statements retain no authored source span",
    );
    let HirStatementKind::Expr(value) = &statement.kind else {
        panic!("test statement should retain its option construction");
    };
    assert_eq!(*value, variant, "scalar remapping preserves expression IDs");
    let HirExpressionKind::VariantConstruct {
        fields: remapped_fields,
        ..
    } = &module.executable.hir.expressions.expression(*value).kind
    else {
        panic!("test statement should retain its option construction");
    };
    assert_eq!(
        *remapped_fields, fields,
        "scalar remapping preserves field ranges"
    );
    let fields = module
        .executable
        .hir
        .expressions
        .variant_fields(*remapped_fields);
    assert_eq!(
        fields[0].name.map(|name| merged_string_table.resolve(name)),
        Some("value"),
        "variant payload names should resolve through the merged string table"
    );

    let reachability = collect_reachability_from_function_link_facts(
        &module.link_facts.functions,
        &[FunctionId(0)],
    )
    .expect("remapped function facts should remain linkable");
    assert_eq!(
        reachability.reachable_map_uses[0].span, None,
        "synthetic link facts retain no authored source span",
    );

    // Runtime asset identity remains filesystem-owned rather than string-table-owned.
    let import = &module.link_facts.external_import_candidates[0];
    assert_eq!(import.package_id, ExternalPackageId(11));
    assert_eq!(
        import.runtime_asset.as_ref().unwrap().canonical_source_path,
        asset_path
    );

    // The metadata entry path is a PathBuf, not interned, so it is preserved.
    assert_eq!(
        module
            .metadata
            .entry
            .as_ref()
            .expect("remap fixture represents an active entry root")
            .entry_point,
        entry_point
    );
}

#[test]
fn entry_assembly_rejects_reachable_external_function_without_package_owner() {
    let mut hir_module = minimal_hir_module();
    hir_module.blocks[0].statements.push(HirStatement {
        id: HirNodeId(99),
        kind: HirStatementKind::Call {
            target: CallTarget::External(ExternalFunctionId::Synthetic(99_999)),
            args: HirValueRange::empty(),
            results: Vec::new(),
        },
        span: None,
    });
    let function_link_facts = collect_module_function_link_facts(&hir_module)
        .expect("test HIR should produce function link facts");
    let module = Module {
        executable: ModuleExecutable {
            hir: hir_module,
            resource_table: ModuleResourceTable::new(),
            type_environment: TypeEnvironment::new(),
            borrow_analysis: BorrowCheckReport::default(),
            numeric_proofs: NumericProofs::default(),
            path_table: Arc::new(PathInternerFork::empty().snapshot_table()),
        },
        link_facts: ModuleLinkFacts {
            external_package_registry: Arc::new(ExternalPackageRegistry::new()),
            external_import_candidates: vec![],
            functions: function_link_facts,
        },
        metadata: ModuleCompilerMetadata {
            entry: Some(EntryRootMetadata {
                entry_point: PathBuf::from("@entry.moth"),
                entry_source: SourceId::from_index(0),
                const_top_level_fragments: vec![],
                missing_required_slots: Vec::new(),
                root_activity: ModuleRootActivity {
                    runtime_fragment_count: 1,
                },
            }),
            doc_fragments: vec![],
            materialisation_context: None,
        },
    };

    let error = match crate::build_system::test_support::project_compilation_from_test_modules(
        vec![module],
    ) {
        Ok(_) => panic!("missing external package ownership should violate entry assembly"),
        Err(ProjectAssemblyError::Infrastructure(error)) => error,
        Err(
            ProjectAssemblyError::Diagnostic { .. } | ProjectAssemblyError::MissingRootSlots { .. },
        ) => {
            panic!("entry assembly invariant must remain an infrastructure error")
        }
    };
    assert!(error.message.contains("has no owning package"));
}

#[test]
fn frontend_compilation_retains_project_artefact_interfaces() {
    // WHAT: a successful project artefact keeps its published interface after the frontend
    //       handoff instead of being flattened into a bare `Module`.
    // WHY: completed artefacts are retained so interface closure, fingerprints and link owners
    //      can consume them after `compile_project_frontend` returns.
    let entry = minimal_lane_module(PathBuf::from("@entry.moth"), true);
    let facade = minimal_lane_module(PathBuf::from("@mod.moth"), false);
    let frontend = test_frontend_from_project_modules(vec![entry, facade]);
    let artifact = frontend
        .project
        .modules
        .artifact(ModuleId::from_index(0))
        .expect("valid module id")
        .expect("project entry module should be successful");
    assert!(
        artifact
            .module
            .metadata
            .entry
            .as_ref()
            .expect("project artefact retains entry metadata")
            .root_activity
            .runtime_fragment_count
            > 0,
        "project artefact root activity is retained"
    );
    assert!(
        artifact.normal_interface.is_none(),
        "an entry-only artefact publishes no facade"
    );
    let facade_artifact = frontend
        .project
        .modules
        .artifact(ModuleId::from_index(1))
        .expect("valid facade module id")
        .expect("project facade module should be successful");
    assert_eq!(
        facade_artifact
            .normal_interface
            .as_ref()
            .expect("the published facade artefact carries its normal interface")
            .module_origin
            .role(),
        ModuleRootRole::Normal,
        "artefact interface survives the handoff"
    );

    let compilation = ProjectCompilation::from_frontend(frontend)
        .expect("one entry plus one facade assembles one entry");
    assert_eq!(compilation.module_count(), 2, "both base modules");
    let retained = compilation
        .project
        .modules
        .artifact(ModuleId::from_index(1))
        .expect("valid facade module id")
        .expect("success-only compilation retains the artefact");
    assert_eq!(
        retained
            .normal_interface
            .as_ref()
            .expect("the retained artefact carries its normal facade")
            .module_origin
            .role(),
        ModuleRootRole::Normal,
        "completed public interface remains accessible after success-only conversion"
    );
    assert_eq!(
        compilation.entries().len(),
        1,
        "the entry root creates one entry"
    );
}

#[test]
fn source_package_artefacts_are_retained_but_never_project_entries() {
    // WHAT: source-package artefacts are retained immutably (root activity intact) yet never
    //       selected as project entries. Entry selection resolves the project graph's normal
    //       entry identities through the retained mapping rather than mutating package metadata.
    // WHY: package `root_activity` is never cleared to suppress entries; the separate graph
    //      boundaries keep package modules out of project entry selection.
    let active_project = minimal_lane_module(PathBuf::from("src/@entry.moth"), true);
    let package_root =
        minimal_lane_module(PathBuf::from("packages/core/html/@package.moth"), false);

    let frontend = test_frontend_with_source_package(active_project, package_root);
    assert_eq!(frontend.source_packages.len(), 1);
    assert!(
        frontend
            .source_packages
            .get(0)
            .expect("package boundary retained")
            .boundary
            .modules
            .artifact(ModuleId::from_index(0))
            .expect("valid package module id")
            .expect("package root should be successful")
            .module
            .metadata
            .entry
            .is_none(),
        "a source-package facade root carries no entry metadata"
    );

    let compilation = ProjectCompilation::from_frontend(frontend)
        .expect("project and package artefacts should assemble");
    assert_eq!(compilation.module_count(), 2, "both base modules retained");
    assert_eq!(
        compilation.entries().len(),
        1,
        "only the project-boundary module becomes an entry"
    );
    // Package module metadata is untouched: its root activity still marks it as active.
    let package_module = compilation
        .modules()
        .nth(1)
        .expect("package module retained");
    assert!(
        package_module.metadata.entry.is_none(),
        "a source-package facade root carries no entry metadata"
    );
}

fn test_package_registry(packages: Vec<CompiledSourcePackage>) -> CompletedSourcePackageRegistry {
    let mut registry = CompletedSourcePackageRegistry::new();
    for package in packages {
        registry
            .publish(package, &[])
            .expect("test package should publish without dependencies");
    }
    registry
}

fn test_frontend_from_project_modules(modules: Vec<Module>) -> ProjectFrontendCompilation {
    let project = test_graph_boundary(modules, "test", "");
    ProjectFrontendCompilation::new(
        project,
        CompletedSourcePackageRegistry::new(),
        ResourceInputRegistry::new(),
        Vec::new(),
        synthetic_source_root(),
    )
    .expect("test project boundary should validate")
}

fn test_frontend_with_source_package(
    project_module: Module,
    package_module: Module,
) -> ProjectFrontendCompilation {
    let project = test_graph_boundary(vec![project_module], "test", "page");
    let package = test_graph_boundary(vec![package_module], "html", "");
    let package_identity =
        StablePackageIdentity::source_package(PackageOrigin::ProjectLocal, "html");
    ProjectFrontendCompilation::new(
        project,
        test_package_registry(vec![CompiledSourcePackage {
            package_identity,
            root_module_id: ModuleId::from_index(0),
            boundary: package,
        }]),
        ResourceInputRegistry::new(),
        Vec::new(),
        synthetic_source_root(),
    )
    .expect("test frontend should validate")
}

fn test_graph_boundary(
    modules: Vec<Module>,
    package_name: &str,
    module_path: &str,
) -> CompiledGraphBoundary {
    let module_count = modules.len();
    // A module with entry metadata models an executable entry; modules without it model API-only
    // facades, so each graph node keeps exactly the roots its published interface describes.
    let roles = modules
        .iter()
        .map(|module| {
            if module.metadata.entry.is_some() {
                ModuleRootRole::Entry
            } else {
                ModuleRootRole::Normal
            }
        })
        .collect::<Vec<_>>();
    let origins = (0..module_count)
        .map(|index| {
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local(package_name),
                if module_path.is_empty() {
                    format!("module_{index}")
                } else {
                    module_path.to_owned()
                },
                roles[index],
            )
        })
        .collect::<Vec<_>>();
    let graph = ProjectModuleGraph::from_standalone_roots(
        origins
            .iter()
            .cloned()
            .zip((0..module_count).map(|index| PathBuf::from(format!("@module_{index}.moth"))))
            .collect(),
    );
    let mut store = ModuleArtifactStore::new(module_count);
    for (index, module) in modules.into_iter().enumerate() {
        store
            .publish_success(
                ModuleId::from_index(index),
                CompiledModuleArtifact {
                    module,
                    normal_interface: (roles[index] == ModuleRootRole::Normal)
                        .then(|| empty_test_interface_for_origin(origins[index].clone())),
                    support_interface: None,
                },
            )
            .expect("test store should publish each module");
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

fn empty_test_interface(module_path: String) -> PublicSemanticInterface {
    empty_test_interface_for_origin(StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("test"),
        module_path,
        ModuleRootRole::Normal,
    ))
}

fn empty_test_interface_for_origin(
    module_origin: StableModuleOriginIdentity,
) -> PublicSemanticInterface {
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

#[test]
fn dense_lookup_resolves_wave_publication_out_of_module_id_order() {
    let mut store = ModuleArtifactStore::new(3);
    store
        .publish_success(
            ModuleId::from_index(2),
            CompiledModuleArtifact {
                module: minimal_lane_module(PathBuf::from("high/@mod.moth"), true),
                normal_interface: Some(empty_test_interface("high".to_owned())),
                support_interface: None,
            },
        )
        .expect("higher-ID provider should publish first");
    store
        .publish_success(
            ModuleId::from_index(1),
            CompiledModuleArtifact {
                module: minimal_lane_module(PathBuf::from("low/@mod.moth"), true),
                normal_interface: Some(empty_test_interface("low".to_owned())),
                support_interface: None,
            },
        )
        .expect("lower-ID consumer should publish second");
    store
        .mark_diagnosed(ModuleId::from_index(0))
        .expect("diagnosed slot should transition");

    let high = store
        .artifact(ModuleId::from_index(2))
        .expect("valid high module id")
        .expect("high module should be successful");
    assert!(
        high.module
            .metadata
            .entry
            .as_ref()
            .expect("high module represents an active root")
            .entry_point
            .ends_with("high/@mod.moth")
    );
    let low = store
        .artifact(ModuleId::from_index(1))
        .expect("valid low module id")
        .expect("low module should be successful");
    assert!(
        low.module
            .metadata
            .entry
            .as_ref()
            .expect("low module represents an active root")
            .entry_point
            .ends_with("low/@mod.moth")
    );
    assert!(
        store
            .artifact(ModuleId::from_index(0))
            .expect("valid diagnosed module id")
            .is_none(),
        "diagnosed modules expose no artefact"
    );

    let order = store
        .successful_artefacts_in_module_id_order()
        .map(|artifact| {
            artifact
                .module
                .metadata
                .entry
                .as_ref()
                .expect("ordered artefacts represent active roots")
                .entry_point
                .clone()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        order,
        vec![
            PathBuf::from("low/@mod.moth"),
            PathBuf::from("high/@mod.moth")
        ],
        "iteration must be deterministic in ModuleId order, not wave order"
    );
}

#[test]
fn duplicate_declaration_inside_one_materialisation_context_raises_compiler_bug() {
    let identity = generated_test_identity("dup").declaration().clone();
    let expected_message = format!(
        "Generated declaration identity {:?} is duplicated inside one materialisation context",
        identity
    );
    let mut store = ModuleArtifactStore::new(1);
    let mut module = minimal_lane_module(PathBuf::from("dup.moth"), true);
    module.metadata.materialisation_context = Some(Arc::new(
        ModuleMaterialisationContext::from_identities_for_test(vec![identity.clone(), identity]),
    ));

    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        store.publish_success(
            ModuleId::from_index(0),
            CompiledModuleArtifact {
                module,
                normal_interface: Some(empty_test_interface("dup".to_owned())),
                support_interface: None,
            },
        )
    }))
    .expect_err("duplicate materialisation identities must raise a compiler bug");
    let report = payload
        .downcast::<CompilerBugReport>()
        .unwrap_or_else(|_| panic!("expected a CompilerBugReport payload"));
    assert_eq!(report.stage, CompilerStage::ProjectBuildAssembly);
    assert_eq!(report.message.as_ref(), expected_message.as_str());

    assert_eq!(store.artifact_count(), 0);
    assert_eq!(
        store.slot(ModuleId::from_index(0)).unwrap(),
        ProviderSlot::Unavailable
    );
    assert_eq!(store.materialisation_locations().count(), 0);
}

#[test]
fn materialisation_lookup_resolves_the_exact_template_row() {
    let first_identity = generated_test_identity("first").declaration().clone();
    let second_identity = generated_test_identity("second").declaration().clone();
    let origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("rows"),
        "rows".to_owned(),
        ModuleRootRole::Normal,
    );
    let graph =
        ProjectModuleGraph::from_standalone_roots(vec![(origin, PathBuf::from("rows.moth"))]);
    let mut store = ModuleArtifactStore::new(1);
    let mut module = minimal_lane_module(PathBuf::from("rows.moth"), true);
    module.metadata.materialisation_context = Some(Arc::new(
        ModuleMaterialisationContext::from_identities_for_test(vec![
            first_identity,
            second_identity.clone(),
        ]),
    ));
    store
        .publish_success(
            ModuleId::from_index(0),
            CompiledModuleArtifact {
                module,
                normal_interface: Some(empty_test_interface("rows".to_owned())),
                support_interface: None,
            },
        )
        .expect("row context should publish");

    let (_, location) = store
        .materialisation_locations()
        .find(|(identity, _)| **identity == second_identity)
        .expect("the second identity should be published with its own row");
    assert_eq!(
        location.row_index, 1,
        "the row index must be the declaring context's own position, not the publication order"
    );
    let _context = store.materialisation_context_at(location);
    let _ = graph;
}

#[test]
fn same_generated_declaration_across_project_and_package_boundaries_fails() {
    let identity = generated_test_identity("shared").declaration().clone();
    let expected_message = format!(
        "Generated declaration identity {:?} is published by both project module 0 and source package @html",
        identity
    );
    let mut project_module = minimal_lane_module(PathBuf::from("@entry.moth"), true);
    project_module.metadata.materialisation_context = Some(Arc::new(
        ModuleMaterialisationContext::from_identities_for_test(vec![identity.clone()]),
    ));
    let project = test_graph_boundary(vec![project_module], "test", "page");

    let mut package_module = minimal_lane_module(PathBuf::from("@mod.moth"), false);
    package_module.metadata.materialisation_context = Some(Arc::new(
        ModuleMaterialisationContext::from_identities_for_test(vec![identity]),
    ));
    let package = test_graph_boundary(vec![package_module], "html", "");

    let registry = test_package_registry(vec![CompiledSourcePackage {
        package_identity: StablePackageIdentity::source_package(
            PackageOrigin::ProjectLocal,
            "html",
        ),
        root_module_id: ModuleId::from_index(0),
        boundary: package,
    }]);

    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ProjectFrontendCompilation::new(
            project,
            registry,
            ResourceInputRegistry::new(),
            Vec::new(),
            synthetic_source_root(),
        )
    }));
    let report = match payload {
        Err(payload) => payload
            .downcast::<CompilerBugReport>()
            .unwrap_or_else(|_| panic!("expected a CompilerBugReport payload")),
        Ok(_) => panic!("one declaration identity must not cross boundaries"),
    };
    assert_eq!(report.stage, CompilerStage::ProjectBuildAssembly);
    assert_eq!(report.message.as_ref(), expected_message.as_str());
}

/// WHAT: seeding one boundary borrows the completed package row index instead of copying it.
/// WHY:  copying every completed package row per canonical boundary rehashes the same rows once
///       per package. Many independent packages then make canonical publication quadratic.
#[test]
fn seeding_many_completed_packages_borrows_their_materialisation_rows() {
    const PACKAGE_COUNT: usize = 32;

    let mut expected_origins = Vec::with_capacity(PACKAGE_COUNT);
    let mut expected_declarations = Vec::with_capacity(PACKAGE_COUNT);
    let mut packages = Vec::with_capacity(PACKAGE_COUNT * 2);
    for index in 0..PACKAGE_COUNT {
        let name = format!("const_{index}");
        let module_origin = StableModuleOriginIdentity::from_portable_path(
            StablePackageIdentity::project_local(&name),
            String::new(),
            ModuleRootRole::Normal,
        );
        let origin = OriginFunctionId::new_free(module_origin, "decorate".to_owned());
        expected_origins.push(origin.clone());
        let mut module = minimal_lane_module(PathBuf::from("@mod.moth"), false);
        module.metadata.materialisation_context = Some(Arc::new(
            ModuleMaterialisationContext::from_const_origins_for_test(vec![Some(origin)]),
        ));
        packages.push(CompiledSourcePackage {
            package_identity: StablePackageIdentity::source_package(
                PackageOrigin::ProjectLocal,
                &name,
            ),
            root_module_id: ModuleId::from_index(0),
            boundary: test_graph_boundary(vec![module], &name, ""),
        });

        let name = format!("generic_{index}");
        let declaration = generated_identity(&name).declaration().clone();
        expected_declarations.push(declaration.clone());
        let mut module = minimal_lane_module(PathBuf::from("@mod.moth"), false);
        module.metadata.materialisation_context = Some(Arc::new(
            ModuleMaterialisationContext::from_identities_for_test(vec![declaration]),
        ));
        packages.push(CompiledSourcePackage {
            package_identity: StablePackageIdentity::source_package(
                PackageOrigin::ProjectLocal,
                &name,
            ),
            root_module_id: ModuleId::from_index(0),
            boundary: test_graph_boundary(vec![module], &name, ""),
        });
    }
    let completed = test_package_registry(packages);

    let registry = seed_completed_package_materialisations(&completed);

    assert_eq!(
        registry.local_materialisation_count(),
        0,
        "the boundary seed must not copy completed package rows into its local maps"
    );
    assert_eq!(
        registry.borrowed_completed_entry_count(),
        PACKAGE_COUNT * 2,
        "every completed generic and const row must resolve through the borrowed index"
    );
    for origin in &expected_origins {
        assert!(
            registry.const_function(origin).is_some(),
            "the borrowed seed must resolve every package const row"
        );
    }
    for declaration in &expected_declarations {
        assert!(
            registry.resolves_materialisation(declaration),
            "the borrowed seed must resolve every package generic row"
        );
    }
}

#[test]
fn same_const_origin_across_project_and_package_boundaries_fails() {
    let origin = OriginFunctionId::new_free(
        StableModuleOriginIdentity::from_portable_path(
            StablePackageIdentity::project_local("html"),
            String::new(),
            ModuleRootRole::Normal,
        ),
        "decorate".to_owned(),
    );
    let expected_message = format!(
        "Const function origin {:?} is published by both project module 0 and source package @html",
        origin
    );
    let mut project_module = minimal_lane_module(PathBuf::from("@entry.moth"), true);
    project_module.metadata.materialisation_context = Some(Arc::new(
        ModuleMaterialisationContext::from_const_origins_for_test(vec![Some(origin.clone())]),
    ));
    let project = test_graph_boundary(vec![project_module], "test", "page");

    let mut package_module = minimal_lane_module(PathBuf::from("@mod.moth"), false);
    package_module.metadata.materialisation_context = Some(Arc::new(
        ModuleMaterialisationContext::from_const_origins_for_test(vec![Some(origin)]),
    ));
    let package = test_graph_boundary(vec![package_module], "html", "");

    let registry = test_package_registry(vec![CompiledSourcePackage {
        package_identity: StablePackageIdentity::source_package(
            PackageOrigin::ProjectLocal,
            "html",
        ),
        root_module_id: ModuleId::from_index(0),
        boundary: package,
    }]);

    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ProjectFrontendCompilation::new(
            project,
            registry,
            ResourceInputRegistry::new(),
            Vec::new(),
            synthetic_source_root(),
        )
    }));
    let report = match payload {
        Err(payload) => payload
            .downcast::<CompilerBugReport>()
            .unwrap_or_else(|_| panic!("expected a CompilerBugReport payload")),
        Ok(_) => panic!("one const origin must not cross boundaries"),
    };
    assert_eq!(report.stage, CompilerStage::ProjectBuildAssembly);
    assert_eq!(report.message.as_ref(), expected_message.as_str());
}

#[test]
fn source_packages_cannot_publish_the_same_const_origin() {
    let origin = OriginFunctionId::new_free(
        StableModuleOriginIdentity::from_portable_path(
            StablePackageIdentity::project_local("const_a"),
            String::new(),
            ModuleRootRole::Normal,
        ),
        "decorate".to_owned(),
    );
    let package = |name: &str, origin: OriginFunctionId| {
        let mut module = minimal_lane_module(PathBuf::from("@mod.moth"), false);
        module.metadata.materialisation_context = Some(Arc::new(
            ModuleMaterialisationContext::from_const_origins_for_test(vec![Some(origin)]),
        ));
        CompiledSourcePackage {
            package_identity: StablePackageIdentity::source_package(
                PackageOrigin::ProjectLocal,
                name,
            ),
            root_module_id: ModuleId::from_index(0),
            boundary: test_graph_boundary(vec![module], name, ""),
        }
    };

    let mut registry = CompletedSourcePackageRegistry::new();
    registry
        .publish(package("const_a", origin.clone()), &[])
        .expect("the first package const row should publish");
    let failure = registry
        .publish(package("const_b", origin.clone()), &[])
        .expect_err("a const origin published by two packages must be rejected");
    assert_eq!(
        failure.message.as_ref(),
        format!(
            "Const function origin {:?} was published by source packages @const_a and @const_b",
            origin
        )
    );
}

#[test]
fn source_package_boundaries_never_cross_address_overlapping_module_ids() {
    let package_a = test_graph_boundary(
        vec![minimal_lane_module(
            PathBuf::from("packages/a/@mod.moth"),
            false,
        )],
        "a",
        "",
    );
    let package_b = test_graph_boundary(
        vec![minimal_lane_module(
            PathBuf::from("packages/b/@mod.moth"),
            false,
        )],
        "b",
        "",
    );
    let project = test_graph_boundary(
        vec![minimal_lane_module(PathBuf::from("@entry.moth"), true)],
        "test",
        "page",
    );
    let frontend = ProjectFrontendCompilation::new(
        project,
        test_package_registry(vec![
            CompiledSourcePackage {
                package_identity: StablePackageIdentity::source_package(
                    PackageOrigin::ProjectLocal,
                    "a",
                ),
                root_module_id: ModuleId::from_index(0),
                boundary: package_a,
            },
            CompiledSourcePackage {
                package_identity: StablePackageIdentity::source_package(
                    PackageOrigin::ProjectLocal,
                    "b",
                ),
                root_module_id: ModuleId::from_index(0),
                boundary: package_b,
            },
        ]),
        ResourceInputRegistry::new(),
        Vec::new(),
        synthetic_source_root(),
    )
    .expect("overlapping package module ids should stay isolated");

    let package_a_module = frontend
        .source_packages
        .iter()
        .next()
        .expect("package a retained")
        .boundary
        .modules
        .artifact(ModuleId::from_index(0))
        .expect("valid package a id")
        .expect("package a root should be successful");
    assert!(
        package_a_module.module.metadata.entry.is_none(),
        "package a root is an API facade, never an entry"
    );
    let package_b_module = frontend
        .source_packages
        .iter()
        .nth(1)
        .expect("package b retained")
        .boundary
        .modules
        .artifact(ModuleId::from_index(0))
        .expect("valid package b id")
        .expect("package b root should be successful");
    assert!(
        package_b_module.module.metadata.entry.is_none(),
        "package b root is an API facade, never an entry"
    );

    let compilation = ProjectCompilation::from_frontend(frontend)
        .expect("overlapping package module ids should assemble");
    assert_eq!(compilation.module_count(), 3);
    let entry_paths = compilation
        .modules()
        .filter_map(|module| module.metadata.entry.as_ref())
        .map(|entry| entry.entry_point.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        entry_paths.len(),
        1,
        "package roots are API facades; only the project root is an entry"
    );
    assert!(entry_paths[0].ends_with("@entry.moth"));
}

#[test]
fn boundary_outcome_sorting_is_independent_of_wave_order() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let mut boundary = CompiledGraphBoundary {
        structure: ProjectModuleGraph::from_standalone_roots(Vec::new()),
        modules: ModuleArtifactStore::new(0),
        generated: BoundaryGeneratedFunctionStore::default(),
        diagnosed: vec![
            DiagnosedModule {
                module_id: ModuleId::from_index(2),
                diagnostics: test_prepared_diagnostics("z.moth", &mut string_table),
            },
            DiagnosedModule {
                module_id: ModuleId::from_index(0),
                diagnostics: test_prepared_diagnostics("a.moth", &mut string_table),
            },
        ],
        blocked: vec![
            BlockedModule {
                module_id: ModuleId::from_index(1),
                required_provider: BlockedProvider::Module(ModuleId::from_index(0)),
            },
            BlockedModule {
                module_id: ModuleId::from_index(0),
                required_provider: BlockedProvider::Module(ModuleId::from_index(2)),
            },
        ],
        scheduling_cutoff: None,
    };

    boundary.sort_outcomes();

    let diagnosed_order = boundary
        .diagnosed
        .iter()
        .map(|module| module.module_id.index())
        .collect::<Vec<_>>();
    assert_eq!(diagnosed_order, vec![0, 2]);
    let blocked_order = boundary
        .blocked
        .iter()
        .map(|module| module.module_id.index())
        .collect::<Vec<_>>();
    assert_eq!(blocked_order, vec![0, 1]);
}

fn test_prepared_diagnostics(
    _module_path: &str,
    string_table: &mut StringTable,
) -> PreparedDiagnosticBatch {
    let name = string_table.intern("missing_name");
    let diagnostic = names_declarations::unknown_value_name(name, None);
    PreparedDiagnosticBatch::capture_from_bag(
        DiagnosticBag::from(diagnostic),
        string_table.clone(),
        None,
        None,
    )
    .classify_premerge()
    .expect("user diagnostic should classify")
}

#[test]
fn successful_warning_sink_preserves_boundary_and_lane_order() {
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());

    {
        let (strings, mut sink) = warning_owner.compiler_parts_mut();
        let environment = TypeEnvironment::new();

        stage_successful_warning(
            &mut sink,
            strings,
            &environment,
            SuccessfulWarningBoundary::Project,
            SuccessfulWarningPosition::Configuration,
            "project_configuration.moth",
        );
        stage_successful_warning(
            &mut sink,
            strings,
            &environment,
            SuccessfulWarningBoundary::Project,
            SuccessfulWarningPosition::GeneratedSidecar(1),
            "project_sidecar_1.moth",
        );
        stage_successful_warning(
            &mut sink,
            strings,
            &environment,
            SuccessfulWarningBoundary::Project,
            SuccessfulWarningPosition::BaseModule(2),
            "project_base_2.moth",
        );
        stage_successful_warning(
            &mut sink,
            strings,
            &environment,
            SuccessfulWarningBoundary::Project,
            SuccessfulWarningPosition::BaseModule(0),
            "project_base_0.moth",
        );
        stage_successful_warning(
            &mut sink,
            strings,
            &environment,
            SuccessfulWarningBoundary::Project,
            SuccessfulWarningPosition::GeneratedSidecar(0),
            "project_sidecar_0.moth",
        );

        let package_1 = SuccessfulWarningBoundary::SourcePackage(1);
        sink.set_source_package_identity(
            package_1,
            StablePackageIdentity::source_package(PackageOrigin::ProjectLocal, "package_1"),
        );
        stage_successful_warning(
            &mut sink,
            strings,
            &environment,
            package_1,
            SuccessfulWarningPosition::BaseModule(0),
            "package_1_base_0.moth",
        );
        stage_successful_warning(
            &mut sink,
            strings,
            &environment,
            package_1,
            SuccessfulWarningPosition::GeneratedSidecar(0),
            "package_1_sidecar_0.moth",
        );

        let package_0 = SuccessfulWarningBoundary::SourcePackage(0);
        sink.set_source_package_identity(
            package_0,
            StablePackageIdentity::source_package(PackageOrigin::ProjectLocal, "package_0"),
        );
        stage_successful_warning(
            &mut sink,
            strings,
            &environment,
            package_0,
            SuccessfulWarningPosition::GeneratedSidecar(0),
            "package_0_sidecar_0.moth",
        );
        stage_successful_warning(
            &mut sink,
            strings,
            &environment,
            package_0,
            SuccessfulWarningPosition::BaseModule(0),
            "package_0_base_0.moth",
        );

        sink.commit_boundary(SuccessfulWarningBoundary::Project, None);
        sink.commit_boundary(
            package_0,
            Some(Arc::new(
                crate::compiler_frontend::source::SourceDatabase::empty(),
            )),
        );
        sink.commit_boundary(
            package_1,
            Some(Arc::new(
                crate::compiler_frontend::source::SourceDatabase::empty(),
            )),
        );
        stage_successful_warning(
            &mut sink,
            strings,
            &environment,
            SuccessfulWarningBoundary::Project,
            SuccessfulWarningPosition::CommandTail,
            "late_command.moth",
        );
        sink.commit_boundary(SuccessfulWarningBoundary::Project, None);
    }

    let messages = warning_owner
        .finish_successful_warnings(())
        .expect("staged successful warnings should freeze");
    let messages = match messages {
        CompilationOutcome::Success {
            warnings: Some(messages),
            ..
        } => messages,
        other => panic!("the staged warning lanes should produce reports: {other:?}"),
    };
    let rendered_names = messages
        .iter_severity(DiagnosticSeverity::Warning)
        .map(|(report, view)| {
            let facts = view
                .family_view::<UnknownValueNameView>()
                .expect("warning should retain its typed name fact");
            let context = DiagnosticRenderContext::for_report(report);
            context.string_table.resolve(facts.name).to_owned()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rendered_names,
        vec![
            "project_configuration.moth",
            "project_base_0.moth",
            "project_base_2.moth",
            "project_sidecar_0.moth",
            "project_sidecar_1.moth",
            "package_0_base_0.moth",
            "package_0_sidecar_0.moth",
            "package_1_base_0.moth",
            "package_1_sidecar_0.moth",
            "late_command.moth",
        ],
        "command warning publication order changed",
    );
    assert_eq!(
        usize::try_from(messages.counts().warnings).expect("warning count should fit usize"),
        rendered_names.len()
    );
    assert_eq!(messages.counts().errors, 0);
    let rendered_codes = messages
        .iter_severity(DiagnosticSeverity::Warning)
        .map(|(_, view)| view.descriptor().code.to_owned())
        .collect::<Vec<_>>();
    assert_eq!(rendered_codes.len(), rendered_names.len());
    assert!(
        rendered_codes.windows(2).all(|pair| pair[0] == pair[1]),
        "all staged warning codes should remain identical: {rendered_codes:?}"
    );
}

#[test]
fn project_and_package_boundaries_may_contain_equal_generated_identities() {
    let shared_identity = generated_test_identity("shared");
    let package_origin = package_origin_identity("sharedpkg", "sharedpkg/@mod.moth");
    let package_facade = OriginFunctionId::new_free(package_origin, "facade".to_owned());

    let project_module = lane_module_with_generated_and_cross_module_calls(
        PathBuf::from("@entry.moth"),
        true,
        Some(shared_identity.clone()),
        std::slice::from_ref(&package_facade),
    );
    let mut package_module = lane_module_with_generated_and_cross_module_calls(
        PathBuf::from("packages/sharedpkg/@mod.moth"),
        false,
        Some(shared_identity.clone()),
        &[],
    );
    package_module
        .executable
        .hir
        .function_ids_by_origin
        .insert(package_facade, FunctionId(0));

    let mut project = test_graph_boundary(vec![project_module], "test", "page");
    project.generated = {
        let mut store = BoundaryGeneratedFunctionStore::default();
        store.push_completed_for_test(CompletedGeneratedFunction {
            identity: shared_identity.clone(),
            summary: generated_test_summary(),
            sidecar: lane_sidecar(
                shared_identity.clone(),
                PathBuf::from("project_shared_generated.moth"),
            ),
        });
        store
    };
    let mut package = test_graph_boundary(vec![package_module], "sharedpkg", "");
    package.generated = {
        let mut store = BoundaryGeneratedFunctionStore::default();
        store.push_completed_for_test(CompletedGeneratedFunction {
            identity: shared_identity.clone(),
            summary: generated_test_summary(),
            sidecar: lane_sidecar(
                shared_identity.clone(),
                PathBuf::from("packages/sharedpkg/package_shared_generated.moth"),
            ),
        });
        store
    };

    let frontend = ProjectFrontendCompilation::new(
        project,
        test_package_registry(vec![CompiledSourcePackage {
            package_identity: StablePackageIdentity::source_package(
                PackageOrigin::ProjectLocal,
                "sharedpkg",
            ),
            root_module_id: ModuleId::from_index(0),
            boundary: package,
        }]),
        ResourceInputRegistry::new(),
        Vec::new(),
        synthetic_source_root(),
    )
    .expect("equal generated identities across boundaries should validate");

    let compilation = ProjectCompilation::from_frontend(frontend)
        .expect("equal generated identities across project and package boundaries must assemble");
    let entries = compilation.entries();
    assert_eq!(entries.len(), 1, "one project root becomes one entry");
    let entry = &entries[0];
    assert_eq!(
        entry.linked_modules.len(),
        3,
        "the entry links the package module and both boundary-local sidecars"
    );
    let project_sidecar = entry
        .linked_modules
        .iter()
        .find(|linked| linked.source_domain.is_none())
        .expect("project-boundary sidecar should be linked");
    let package_sidecar = entry
        .linked_modules
        .iter()
        .find(|linked| linked.source_domain.is_some())
        .expect("package-boundary sidecar should be linked");
    let project_name = project_sidecar
        .generated_function_names
        .get(&shared_identity)
        .expect("project boundary owns a symbol for the shared identity");
    let package_name = package_sidecar
        .generated_function_names
        .get(&shared_identity)
        .expect("package boundary owns a symbol for the shared identity");
    assert_ne!(
        project_name, package_name,
        "equal identities in unrelated boundaries must receive distinct symbols"
    );
    assert!(
        entry.all_generated_function_names.contains(project_name)
            && entry.all_generated_function_names.contains(package_name),
        "the entry reserves every generated symbol across boundaries"
    );
}

#[test]
fn package_cannot_resolve_an_unrelated_package_sidecar() {
    let shared_identity = generated_test_identity("shared");
    let package_origin = package_origin_identity("a", "a/@mod.moth");
    let package_facade = OriginFunctionId::new_free(package_origin, "facade".to_owned());

    let project_module = lane_module_with_generated_and_cross_module_calls(
        PathBuf::from("@entry.moth"),
        true,
        None,
        std::slice::from_ref(&package_facade),
    );
    let mut package_a_module = lane_module_with_generated_and_cross_module_calls(
        PathBuf::from("packages/a/@mod.moth"),
        false,
        Some(shared_identity.clone()),
        &[],
    );
    package_a_module
        .executable
        .hir
        .function_ids_by_origin
        .insert(package_facade, FunctionId(0));
    let package_a = test_graph_boundary(vec![package_a_module], "a", "");
    let mut package_b = test_graph_boundary(
        vec![minimal_lane_module(
            PathBuf::from("packages/b/@mod.moth"),
            false,
        )],
        "b",
        "",
    );
    package_b.generated = {
        let mut store = BoundaryGeneratedFunctionStore::default();
        store.push_completed_for_test(CompletedGeneratedFunction {
            identity: shared_identity.clone(),
            summary: generated_test_summary(),
            sidecar: lane_sidecar(
                shared_identity.clone(),
                PathBuf::from("packages/b/generated.moth"),
            ),
        });
        store
    };

    let frontend = ProjectFrontendCompilation::new(
        test_graph_boundary(vec![project_module], "test", "page"),
        test_package_registry(vec![
            CompiledSourcePackage {
                package_identity: StablePackageIdentity::source_package(
                    PackageOrigin::ProjectLocal,
                    "a",
                ),
                root_module_id: ModuleId::from_index(0),
                boundary: package_a,
            },
            CompiledSourcePackage {
                package_identity: StablePackageIdentity::source_package(
                    PackageOrigin::ProjectLocal,
                    "b",
                ),
                root_module_id: ModuleId::from_index(0),
                boundary: package_b,
            },
        ]),
        ResourceInputRegistry::new(),
        Vec::new(),
        synthetic_source_root(),
    )
    .expect("frontend boundaries should validate");

    let error = match ProjectCompilation::from_frontend(frontend) {
        Ok(_) => panic!("a package must not resolve another package's sidecar"),
        Err(ProjectAssemblyError::Infrastructure(error)) => error,
        Err(
            ProjectAssemblyError::Diagnostic { .. } | ProjectAssemblyError::MissingRootSlots { .. },
        ) => {
            panic!("sidecar owner resolution must remain an infrastructure error")
        }
    };
    assert!(
        error.message.contains("in its calling boundary"),
        "unexpected boundary-scoped resolution failure: {error:?}"
    );
}

#[test]
fn independent_packages_publish_equal_generated_identities_in_any_order() {
    let shared_identity = generated_test_identity("shared");
    let facade_a = OriginFunctionId::new_free(
        package_origin_identity("a", "a/@mod.moth"),
        "facade".to_owned(),
    );
    let facade_b = OriginFunctionId::new_free(
        package_origin_identity("b", "b/@mod.moth"),
        "facade".to_owned(),
    );

    let package_module_for = |prefix: &str, facade: &OriginFunctionId| -> Module {
        let mut module = lane_module_with_generated_and_cross_module_calls(
            PathBuf::from(format!("packages/{prefix}/@mod.moth")),
            false,
            Some(shared_identity.clone()),
            &[],
        );
        module
            .executable
            .hir
            .function_ids_by_origin
            .insert(facade.clone(), FunctionId(0));
        module
    };

    let frontend_for = |order: [&str; 2]| -> ProjectFrontendCompilation {
        let (first_prefix, second_prefix) = (order[0], order[1]);
        let project_module = lane_module_with_generated_and_cross_module_calls(
            PathBuf::from("@entry.moth"),
            true,
            None,
            &[
                if first_prefix == "a" {
                    facade_a.clone()
                } else {
                    facade_b.clone()
                },
                if second_prefix == "a" {
                    facade_a.clone()
                } else {
                    facade_b.clone()
                },
            ],
        );
        let packages = order
            .iter()
            .map(|prefix| {
                let facade = if *prefix == "a" { &facade_a } else { &facade_b };
                let mut boundary =
                    test_graph_boundary(vec![package_module_for(prefix, facade)], prefix, "");
                boundary.generated = {
                    let mut store = BoundaryGeneratedFunctionStore::default();
                    store.push_completed_for_test(CompletedGeneratedFunction {
                        identity: shared_identity.clone(),
                        summary: generated_test_summary(),
                        sidecar: lane_sidecar(
                            shared_identity.clone(),
                            PathBuf::from(format!("packages/{prefix}/generated.moth")),
                        ),
                    });
                    store
                };
                CompiledSourcePackage {
                    package_identity: StablePackageIdentity::source_package(
                        PackageOrigin::ProjectLocal,
                        prefix,
                    ),
                    root_module_id: ModuleId::from_index(0),
                    boundary,
                }
            })
            .collect::<Vec<_>>();
        ProjectFrontendCompilation::new(
            test_graph_boundary(vec![project_module], "test", "page"),
            test_package_registry(packages),
            ResourceInputRegistry::new(),
            Vec::new(),
            synthetic_source_root(),
        )
        .expect("frontend should validate")
    };

    let first = frontend_for(["a", "b"]);
    let second = frontend_for(["b", "a"]);

    let symbols_by_prefix = |frontend: ProjectFrontendCompilation| {
        let compilation = ProjectCompilation::from_frontend(frontend)
            .expect("two packages may publish equal generated identities in either order");
        assert_eq!(
            compilation.module_count(),
            5,
            "two package base modules plus one sidecar each, beside the project root"
        );
        let entries = compilation.entries();
        assert_eq!(entries.len(), 1);
        let mut symbols = rustc_hash::FxHashMap::default();
        for linked_module in &entries[0].linked_modules {
            if let Some(name) = linked_module.generated_function_names.get(&shared_identity) {
                let prefix = linked_module
                    .source_domain
                    .expect("package sidecar carries its package domain")
                    .name();
                symbols.insert(prefix.to_owned(), name.clone());
            }
        }
        assert_eq!(
            symbols.len(),
            2,
            "each package boundary resolves its own local symbol for the shared identity"
        );
        symbols
    };

    let first_symbols = symbols_by_prefix(first);
    let second_symbols = symbols_by_prefix(second);
    assert_eq!(
        first_symbols, second_symbols,
        "reversing package registration order must not change any boundary's assigned symbols"
    );

    // Each package remains coherent when the other boundary is removed.
    for prefix in ["a", "b"] {
        let facade = if prefix == "a" {
            facade_a.clone()
        } else {
            facade_b.clone()
        };
        let project_module = lane_module_with_generated_and_cross_module_calls(
            PathBuf::from("@entry.moth"),
            true,
            None,
            &[facade],
        );
        let mut boundary = test_graph_boundary(
            vec![package_module_for(
                prefix,
                if prefix == "a" { &facade_a } else { &facade_b },
            )],
            prefix,
            "",
        );
        boundary.generated = {
            let mut store = BoundaryGeneratedFunctionStore::default();
            store.push_completed_for_test(CompletedGeneratedFunction {
                identity: shared_identity.clone(),
                summary: generated_test_summary(),
                sidecar: lane_sidecar(
                    shared_identity.clone(),
                    PathBuf::from(format!("packages/{prefix}/generated.moth")),
                ),
            });
            store
        };
        let frontend = ProjectFrontendCompilation::new(
            test_graph_boundary(vec![project_module], "test", "page"),
            test_package_registry(vec![CompiledSourcePackage {
                package_identity: StablePackageIdentity::source_package(
                    PackageOrigin::ProjectLocal,
                    prefix,
                ),
                root_module_id: ModuleId::from_index(0),
                boundary,
            }]),
            ResourceInputRegistry::new(),
            Vec::new(),
            synthetic_source_root(),
        )
        .expect("single-package frontend should validate");
        let compilation = ProjectCompilation::from_frontend(frontend)
            .expect("one package alone must stay coherent");
        assert_eq!(compilation.module_count(), 3);
    }
}

fn package_origin_identity(prefix: &str, module_path: &str) -> StableModuleOriginIdentity {
    StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::source_package(PackageOrigin::ProjectLocal, prefix),
        module_path.to_owned(),
        ModuleRootRole::Normal,
    )
}

fn lane_module_with_generated_and_cross_module_calls(
    entry_point: PathBuf,
    active_root: bool,
    generated_call: Option<GeneratedFunctionIdentity>,
    cross_module_calls: &[OriginFunctionId],
) -> Module {
    let mut hir_module = minimal_hir_module();
    if let Some(identity) = generated_call {
        hir_module.blocks[0].statements.push(HirStatement {
            id: HirNodeId(7),
            kind: HirStatementKind::Call {
                target: CallTarget::Generated(Box::new(identity)),
                args: HirValueRange::empty(),
                results: Vec::new(),
            },
            span: None,
        });
    }
    for (index, origin) in cross_module_calls.iter().enumerate() {
        hir_module.blocks[0].statements.push(HirStatement {
            id: HirNodeId(8 + index as u32),
            kind: HirStatementKind::Call {
                target: CallTarget::CrossModule(origin.clone()),
                args: HirValueRange::empty(),
                results: Vec::new(),
            },
            span: None,
        });
    }
    let function_link_facts = collect_module_function_link_facts(&hir_module)
        .expect("test HIR should produce function link facts");
    Module {
        executable: ModuleExecutable {
            hir: hir_module,
            resource_table: ModuleResourceTable::new(),
            type_environment: TypeEnvironment::new(),
            borrow_analysis: BorrowCheckReport::default(),
            numeric_proofs: NumericProofs::default(),
            path_table: Arc::new(PathInternerFork::empty().snapshot_table()),
        },
        link_facts: ModuleLinkFacts {
            external_package_registry: Arc::new(ExternalPackageRegistry::new()),
            external_import_candidates: vec![],
            functions: function_link_facts,
        },
        metadata: ModuleCompilerMetadata {
            entry: active_root.then(|| EntryRootMetadata {
                entry_point,
                entry_source: SourceId::from_index(0),
                const_top_level_fragments: vec![],
                missing_required_slots: Vec::new(),
                root_activity: ModuleRootActivity {
                    runtime_fragment_count: 1,
                },
            }),
            doc_fragments: vec![],
            materialisation_context: None,
        },
    }
}

fn lane_sidecar(
    identity: GeneratedFunctionIdentity,
    entry_point: PathBuf,
) -> GeneratedFunctionSidecar {
    let mut module = minimal_lane_module(entry_point, false);
    module
        .executable
        .hir
        .function_ids_by_generated
        .insert(identity.clone(), FunctionId(0));
    GeneratedFunctionSidecar::new(identity, module)
}

#[test]
fn frontend_boundary_rejects_unfinished_module_slots() {
    let first_root = PathBuf::from("first.moth");
    let second_root = PathBuf::from("second.moth");
    let graph = ProjectModuleGraph::from_standalone_roots(vec![
        (
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local("test"),
                "first".to_owned(),
                ModuleRootRole::Normal,
            ),
            first_root,
        ),
        (
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local("test"),
                "second".to_owned(),
                ModuleRootRole::Normal,
            ),
            second_root,
        ),
    ]);
    let mut store = ModuleArtifactStore::new(2);
    store
        .publish_success(
            ModuleId::from_index(0),
            CompiledModuleArtifact {
                module: minimal_lane_module(PathBuf::from("first.moth"), true),
                normal_interface: Some(empty_test_interface("first".to_owned())),
                support_interface: None,
            },
        )
        .expect("first module should publish");
    let boundary = CompiledGraphBoundary {
        structure: graph,
        modules: store,
        generated: BoundaryGeneratedFunctionStore::default(),
        diagnosed: Vec::new(),
        blocked: Vec::new(),
        scheduling_cutoff: None,
    };
    let error = match ProjectFrontendCompilation::new(
        boundary,
        CompletedSourcePackageRegistry::new(),
        ResourceInputRegistry::new(),
        Vec::new(),
        synthetic_source_root(),
    ) {
        Ok(_) => panic!("an unfinished module slot must reject the frontend boundary"),
        Err(error) => error,
    };
    assert!(
        error.message.contains("never reached a completed outcome"),
        "unexpected frontend-boundary rejection: {error:?}"
    );
}

#[test]
fn mixed_outcomes_remain_valid_for_check_and_reject_success_only_compilation() {
    let graph = ProjectModuleGraph::from_standalone_roots(vec![
        (
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local("test"),
                "success".to_owned(),
                ModuleRootRole::Normal,
            ),
            PathBuf::from("success.moth"),
        ),
        (
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local("test"),
                "diagnosed".to_owned(),
                ModuleRootRole::Normal,
            ),
            PathBuf::from("diagnosed.moth"),
        ),
        (
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local("test"),
                "blocked".to_owned(),
                ModuleRootRole::Normal,
            ),
            PathBuf::from("blocked.moth"),
        ),
    ]);
    let mut store = ModuleArtifactStore::new(3);
    store
        .publish_success(
            ModuleId::from_index(0),
            CompiledModuleArtifact {
                module: minimal_lane_module(PathBuf::from("success.moth"), true),
                normal_interface: Some(empty_test_interface("success".to_owned())),
                support_interface: None,
            },
        )
        .expect("success module should publish");
    store
        .mark_diagnosed(ModuleId::from_index(1))
        .expect("diagnosed slot should transition");
    store
        .mark_blocked(ModuleId::from_index(2))
        .expect("blocked slot should transition");

    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let boundary = CompiledGraphBoundary {
        structure: graph,
        modules: store,
        generated: BoundaryGeneratedFunctionStore::default(),
        diagnosed: vec![DiagnosedModule {
            module_id: ModuleId::from_index(1),
            diagnostics: test_prepared_diagnostics("diagnosed.moth", &mut string_table),
        }],
        blocked: vec![BlockedModule {
            module_id: ModuleId::from_index(2),
            required_provider: BlockedProvider::Module(ModuleId::from_index(1)),
        }],
        scheduling_cutoff: None,
    };

    let frontend = ProjectFrontendCompilation::new(
        boundary,
        CompletedSourcePackageRegistry::new(),
        ResourceInputRegistry::new(),
        Vec::new(),
        synthetic_source_root(),
    )
    .expect("mixed outcomes are a valid retained frontend result for check");
    assert!(frontend.has_diagnosed_or_blocked());

    let error = match ProjectCompilation::from_frontend(frontend) {
        Ok(_) => panic!("diagnosed or blocked modules must reject success-only compilation"),
        Err(ProjectAssemblyError::Infrastructure(error)) => error,
        Err(
            ProjectAssemblyError::Diagnostic { .. } | ProjectAssemblyError::MissingRootSlots { .. },
        ) => {
            panic!("diagnosed or blocked boundary rejection must remain infrastructure")
        }
    };
    assert!(
        error.message.contains("boundary with diagnosed ModuleId"),
        "unexpected success-only rejection: {error:?}"
    );
}
fn stage_successful_warning(
    sink: &mut SuccessfulWarningSink<'_>,
    strings: &mut StringTable,
    environment: &TypeEnvironment,
    boundary: SuccessfulWarningBoundary,
    position: SuccessfulWarningPosition,
    name: &str,
) {
    let warning = test_warning_diagnostic(name, strings);
    let batch = prepared_success_warning(warning, strings, environment);
    sink.append(boundary, position, batch);
}
fn prepared_success_warning(
    warning: DiagnosticDraft,
    string_table: &StringTable,
    environment: &TypeEnvironment,
) -> PreparedDiagnosticBatch {
    PreparedDiagnosticBatch::capture_from_root_string_table(
        DiagnosticBag::from_diagnostics(vec![warning]),
        string_table,
        Some(environment),
        || None,
    )
    .expect("warning drafts should capture against the command-owned string table")
}

fn test_warning_diagnostic(module_path: &str, string_table: &mut StringTable) -> DiagnosticDraft {
    let name = string_table.intern(module_path);
    names_declarations::unknown_value_name(name, None).with_severity(DiagnosticSeverity::Warning)
}

fn generated_test_identity(name: &str) -> GeneratedFunctionIdentity {
    GeneratedFunctionIdentity::new(
        GeneratedDeclarationIdentity::ModulePrivate(ModulePrivateExecutableIdentity::new(
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local("test"),
                "main".to_owned(),
                ModuleRootRole::Normal,
            ),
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

fn generated_test_summary() -> PublicCallSummary {
    PublicCallSummary {
        parameters: Vec::new(),
        return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            success: Lane::Returning(Product::default()),
            ..Default::default()
        })),
        escapes_builtin_failure: false,
        uses_fast_semantics: false,
        may_trap: false,
        may_fail: false,
        may_suspend: false,
    }
}

fn minimal_lane_module(entry_point: PathBuf, active_root: bool) -> Module {
    let hir_module = minimal_hir_module();
    let function_link_facts = collect_module_function_link_facts(&hir_module)
        .expect("test HIR should produce function link facts");
    Module {
        executable: ModuleExecutable {
            hir: hir_module,
            resource_table: ModuleResourceTable::new(),
            type_environment: TypeEnvironment::new(),
            borrow_analysis: BorrowCheckReport::default(),
            numeric_proofs: NumericProofs::default(),
            path_table: Arc::new(PathInternerFork::empty().snapshot_table()),
        },
        link_facts: ModuleLinkFacts {
            external_package_registry: Arc::new(ExternalPackageRegistry::new()),
            external_import_candidates: vec![],
            functions: function_link_facts,
        },
        metadata: ModuleCompilerMetadata {
            entry: active_root.then(|| EntryRootMetadata {
                entry_point,
                entry_source: SourceId::from_index(0),
                const_top_level_fragments: vec![],
                missing_required_slots: Vec::new(),
                root_activity: ModuleRootActivity {
                    runtime_fragment_count: 1,
                },
            }),
            doc_fragments: vec![],
            materialisation_context: None,
        },
    }
}

fn single_node_graph() -> ProjectModuleGraph {
    ProjectModuleGraph::from_standalone_roots(vec![(
        StableModuleOriginIdentity::from_portable_path(
            StablePackageIdentity::project_local("test"),
            "single".to_owned(),
            ModuleRootRole::Normal,
        ),
        PathBuf::from("single.moth"),
    )])
}

#[test]
fn boundary_validation_rejects_diagnosed_lane_mismatch_in_both_directions() {
    // Record present but the slot is successful.
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let mut boundary = test_graph_boundary(
        vec![minimal_lane_module(PathBuf::from("single.moth"), false)],
        "test",
        "single",
    );
    boundary.diagnosed = vec![DiagnosedModule {
        module_id: ModuleId::from_index(0),
        diagnostics: test_prepared_diagnostics("single.moth", &mut string_table),
    }];
    let error = boundary
        .validate_invariants()
        .expect_err("a diagnosed record must hold the diagnosed slot");
    assert!(
        error
            .message
            .contains("does not hold the diagnosed store slot")
    );

    // Slot diagnosed but no record.
    let mut store = ModuleArtifactStore::new(1);
    store
        .mark_diagnosed(ModuleId::from_index(0))
        .expect("slot should transition");
    let boundary = CompiledGraphBoundary {
        structure: single_node_graph(),
        modules: store,
        generated: BoundaryGeneratedFunctionStore::default(),
        diagnosed: Vec::new(),
        blocked: Vec::new(),
        scheduling_cutoff: None,
    };
    let error = boundary
        .validate_invariants()
        .expect_err("a diagnosed slot must own a diagnosed record");
    assert!(error.message.contains("has no diagnosed record"));
}

#[test]
fn boundary_validation_rejects_blocked_lane_mismatch_in_both_directions() {
    let mut store = ModuleArtifactStore::new(1);
    store
        .publish_success(
            ModuleId::from_index(0),
            CompiledModuleArtifact {
                module: minimal_lane_module(PathBuf::from("single.moth"), false),
                normal_interface: Some(empty_test_interface("single".to_owned())),
                support_interface: None,
            },
        )
        .expect("slot should publish");
    let boundary = CompiledGraphBoundary {
        structure: single_node_graph(),
        modules: store,
        generated: BoundaryGeneratedFunctionStore::default(),
        diagnosed: Vec::new(),
        blocked: vec![BlockedModule {
            module_id: ModuleId::from_index(0),
            required_provider: BlockedProvider::Module(ModuleId::from_index(1)),
        }],
        scheduling_cutoff: None,
    };
    let error = boundary
        .validate_invariants()
        .expect_err("a blocked record must hold the blocked slot");
    assert!(
        error
            .message
            .contains("does not hold the blocked store slot")
    );

    let mut store = ModuleArtifactStore::new(1);
    store
        .mark_blocked(ModuleId::from_index(0))
        .expect("slot should transition");
    let boundary = CompiledGraphBoundary {
        structure: single_node_graph(),
        modules: store,
        generated: BoundaryGeneratedFunctionStore::default(),
        diagnosed: Vec::new(),
        blocked: Vec::new(),
        scheduling_cutoff: None,
    };
    let error = boundary
        .validate_invariants()
        .expect_err("a blocked slot must own a blocked record");
    assert!(error.message.contains("has no blocked record"));
}

#[test]
fn boundary_validation_rejects_duplicate_and_overlapping_outcome_lanes() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let mut store = ModuleArtifactStore::new(2);
    store
        .mark_diagnosed(ModuleId::from_index(0))
        .expect("slot 0 should transition");
    store
        .mark_diagnosed(ModuleId::from_index(1))
        .expect("slot 1 should transition");
    let graph = ProjectModuleGraph::from_standalone_roots(vec![
        (
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local("test"),
                "a".to_owned(),
                ModuleRootRole::Normal,
            ),
            PathBuf::from("a.moth"),
        ),
        (
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local("test"),
                "b".to_owned(),
                ModuleRootRole::Normal,
            ),
            PathBuf::from("b.moth"),
        ),
    ]);
    let boundary = CompiledGraphBoundary {
        structure: graph,
        modules: store,
        generated: BoundaryGeneratedFunctionStore::default(),
        diagnosed: vec![
            DiagnosedModule {
                module_id: ModuleId::from_index(0),
                diagnostics: test_prepared_diagnostics("a.moth", &mut string_table),
            },
            DiagnosedModule {
                module_id: ModuleId::from_index(0),
                diagnostics: test_prepared_diagnostics("duplicate.moth", &mut string_table),
            },
        ],
        blocked: Vec::new(),
        scheduling_cutoff: None,
    };
    let error = boundary
        .validate_invariants()
        .expect_err("duplicate diagnosed records must be rejected");
    assert!(
        error
            .message
            .contains("appears more than once in the diagnosed lane")
    );

    let mut store = ModuleArtifactStore::new(2);
    store
        .mark_blocked(ModuleId::from_index(0))
        .expect("slot 0 should transition");
    store
        .mark_blocked(ModuleId::from_index(1))
        .expect("slot 1 should transition");
    let boundary = CompiledGraphBoundary {
        structure: ProjectModuleGraph::from_standalone_roots(vec![
            (
                StableModuleOriginIdentity::from_portable_path(
                    StablePackageIdentity::project_local("test"),
                    "a".to_owned(),
                    ModuleRootRole::Normal,
                ),
                PathBuf::from("a.moth"),
            ),
            (
                StableModuleOriginIdentity::from_portable_path(
                    StablePackageIdentity::project_local("test"),
                    "b".to_owned(),
                    ModuleRootRole::Normal,
                ),
                PathBuf::from("b.moth"),
            ),
        ]),
        modules: store,
        generated: BoundaryGeneratedFunctionStore::default(),
        diagnosed: Vec::new(),
        blocked: vec![
            BlockedModule {
                module_id: ModuleId::from_index(0),
                required_provider: BlockedProvider::Module(ModuleId::from_index(2)),
            },
            BlockedModule {
                module_id: ModuleId::from_index(0),
                required_provider: BlockedProvider::Module(ModuleId::from_index(1)),
            },
        ],
        scheduling_cutoff: None,
    };
    let error = boundary
        .validate_invariants()
        .expect_err("duplicate blocked records must be rejected");
    assert!(
        error
            .message
            .contains("appears more than once in the blocked lane")
    );

    let mut store = ModuleArtifactStore::new(1);
    store
        .mark_diagnosed(ModuleId::from_index(0))
        .expect("slot should transition");
    let boundary = CompiledGraphBoundary {
        structure: single_node_graph(),
        modules: store,
        generated: BoundaryGeneratedFunctionStore::default(),
        diagnosed: vec![DiagnosedModule {
            module_id: ModuleId::from_index(0),
            diagnostics: test_prepared_diagnostics("overlap.moth", &mut string_table),
        }],
        blocked: vec![BlockedModule {
            module_id: ModuleId::from_index(0),
            required_provider: BlockedProvider::Module(ModuleId::from_index(1)),
        }],
        scheduling_cutoff: None,
    };
    let error = boundary
        .validate_invariants()
        .expect_err("diagnosed and blocked lanes must never overlap");
    assert!(error.message.contains("is both diagnosed and blocked"));
}

#[test]
fn source_package_publication_rejects_unavailable_root_slot() {
    let package_boundary = CompiledGraphBoundary {
        structure: ProjectModuleGraph::from_standalone_roots(vec![(
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::source_package(PackageOrigin::ProjectLocal, "pkg"),
                "pkg/@mod.moth".to_owned(),
                ModuleRootRole::Normal,
            ),
            PathBuf::from("pkg/@mod.moth"),
        )]),
        modules: ModuleArtifactStore::new(1),
        generated: BoundaryGeneratedFunctionStore::default(),
        diagnosed: Vec::new(),
        blocked: Vec::new(),
        scheduling_cutoff: None,
    };
    let mut registry = CompletedSourcePackageRegistry::new();
    let error = registry
        .publish(
            CompiledSourcePackage {
                package_identity: StablePackageIdentity::source_package(
                    PackageOrigin::ProjectLocal,
                    "pkg",
                ),
                root_module_id: ModuleId::from_index(0),
                boundary: package_boundary,
            },
            &[],
        )
        .expect_err("an unfinished package boundary must not publish");

    assert!(
        error.message.contains("never reached a completed outcome"),
        "unexpected publication rejection: {error:?}"
    );
    assert_eq!(
        registry.len(),
        0,
        "a failing publication must not retain the package"
    );
}

#[test]
fn materialisation_rows_iterate_in_deterministic_publication_order() {
    let second_identity = generated_test_identity("second");
    let first_identity = generated_test_identity("first");
    let mut store = ModuleArtifactStore::new(2);

    let mut second_module = minimal_lane_module(PathBuf::from("second/@mod.moth"), false);
    second_module.metadata.materialisation_context = Some(Arc::new(
        ModuleMaterialisationContext::from_identities_for_test(vec![
            second_identity.declaration().clone(),
        ]),
    ));
    store
        .publish_success(
            ModuleId::from_index(1),
            CompiledModuleArtifact {
                module: second_module,
                normal_interface: Some(empty_test_interface("second".to_owned())),
                support_interface: None,
            },
        )
        .expect("higher module id publishes first");

    let mut first_module = minimal_lane_module(PathBuf::from("first/@mod.moth"), false);
    first_module.metadata.materialisation_context = Some(Arc::new(
        ModuleMaterialisationContext::from_identities_for_test(vec![
            first_identity.declaration().clone(),
        ]),
    ));
    store
        .publish_success(
            ModuleId::from_index(0),
            CompiledModuleArtifact {
                module: first_module,
                normal_interface: Some(empty_test_interface("first".to_owned())),
                support_interface: None,
            },
        )
        .expect("lower module id publishes second");

    let order = store
        .materialisation_locations()
        .map(|(identity, _)| identity.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        order,
        vec![
            second_identity.declaration().clone(),
            first_identity.declaration().clone()
        ],
        "materialisation rows must iterate in publication order, not hash order"
    );
}

#[test]
fn late_package_duplicate_leaves_registry_unchanged() {
    let shared_identity = generated_test_identity("shared");
    let mut registry = CompletedSourcePackageRegistry::new();

    let mut first_module = minimal_lane_module(PathBuf::from("packages/first/@mod.moth"), false);
    first_module.metadata.materialisation_context = Some(Arc::new(
        ModuleMaterialisationContext::from_identities_for_test(vec![
            shared_identity.declaration().clone(),
        ]),
    ));
    let first_package_id = registry
        .publish(
            CompiledSourcePackage {
                package_identity: StablePackageIdentity::source_package(
                    PackageOrigin::ProjectLocal,
                    "first",
                ),
                root_module_id: ModuleId::from_index(0),
                boundary: test_graph_boundary(vec![first_module], "first", ""),
            },
            &[],
        )
        .expect("first package publishes");

    let mut late_module = minimal_lane_module(PathBuf::from("packages/late/@mod.moth"), false);
    late_module.metadata.materialisation_context = Some(Arc::new(
        ModuleMaterialisationContext::from_identities_for_test(vec![
            shared_identity.declaration().clone(),
        ]),
    ));
    let error = registry
        .publish(
            CompiledSourcePackage {
                package_identity: StablePackageIdentity::source_package(
                    PackageOrigin::ProjectLocal,
                    "late",
                ),
                root_module_id: ModuleId::from_index(0),
                boundary: test_graph_boundary(vec![late_module], "late", ""),
            },
            &[],
        )
        .expect_err("one declaration identity must not cross package boundaries");
    assert!(error.message.contains("published by source packages"));
    assert_eq!(
        registry.len(),
        1,
        "the failing package row must not be appended"
    );
    assert_eq!(registry.by_prefix("late"), None);
    assert_eq!(
        registry.materialisation_owner(shared_identity.declaration()),
        Some(first_package_id),
        "the failing package must leave the first package's row owner unchanged"
    );
}

#[test]
fn generated_names_stay_stable_under_sidecar_publication_reordering() {
    let alpha = generated_test_identity("alpha");
    let beta = generated_test_identity("beta");

    let frontend_for_order = |first: GeneratedFunctionIdentity,
                              second: GeneratedFunctionIdentity| {
        let mut project = test_graph_boundary(
            vec![minimal_lane_module(PathBuf::from("@entry.moth"), true)],
            "test",
            "page",
        );
        let mut store = BoundaryGeneratedFunctionStore::default();
        store.push_completed_for_test(CompletedGeneratedFunction {
            identity: first.clone(),
            summary: generated_test_summary(),
            sidecar: lane_sidecar(first, PathBuf::from("generated_first.moth")),
        });
        store.push_completed_for_test(CompletedGeneratedFunction {
            identity: second.clone(),
            summary: generated_test_summary(),
            sidecar: lane_sidecar(second, PathBuf::from("generated_second.moth")),
        });
        project.generated = store;
        ProjectCompilation::from_frontend(
            ProjectFrontendCompilation::new(
                project,
                CompletedSourcePackageRegistry::new(),
                ResourceInputRegistry::new(),
                Vec::new(),
                synthetic_source_root(),
            )
            .expect("frontend should validate"),
        )
        .expect("sidecar boundaries should assemble")
    };

    let alpha_first = frontend_for_order(alpha.clone(), beta.clone());
    let beta_first = frontend_for_order(beta.clone(), alpha.clone());

    let names_for = |compilation: &ProjectCompilation| -> (String, String) {
        let names = &compilation.entries()[0].generated_function_names;
        (
            names.get(&alpha).expect("alpha name assigned").clone(),
            names.get(&beta).expect("beta name assigned").clone(),
        )
    };
    assert_eq!(
        names_for(&alpha_first),
        names_for(&beta_first),
        "generated symbol names must depend only on stable identity order, not publication order"
    );
}

/// Build one three-slot boundary whose third module was never visited.
fn boundary_with_unvisited_slot(
    cutoff: Option<SchedulingCutoff>,
    string_table: &mut StringTable,
) -> CompiledGraphBoundary {
    let graph = ProjectModuleGraph::from_standalone_roots(
        ["success", "diagnosed", "skipped"]
            .into_iter()
            .map(|path| {
                let root = PathBuf::from(format!("@{path}.moth"));
                (
                    StableModuleOriginIdentity::from_portable_path(
                        StablePackageIdentity::project_local("test"),
                        path.to_owned(),
                        ModuleRootRole::Normal,
                    ),
                    root,
                )
            })
            .collect(),
    );
    let mut store = ModuleArtifactStore::new(3);
    store
        .publish_success(
            ModuleId::from_index(0),
            CompiledModuleArtifact {
                module: minimal_lane_module(PathBuf::from("success.moth"), true),
                normal_interface: Some(empty_test_interface("success".to_owned())),
                support_interface: None,
            },
        )
        .expect("the retained success should publish");
    store
        .mark_diagnosed(ModuleId::from_index(1))
        .expect("the diagnosed slot should transition");
    CompiledGraphBoundary {
        structure: graph,
        modules: store,
        generated: BoundaryGeneratedFunctionStore::default(),
        diagnosed: vec![DiagnosedModule {
            module_id: ModuleId::from_index(1),
            diagnostics: test_prepared_diagnostics("diagnosed.moth", string_table),
        }],
        blocked: Vec::new(),
        scheduling_cutoff: cutoff,
    }
}

#[test]
fn diagnostic_recovery_incomplete_graph_is_not_success() {
    let _path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let boundary =
        boundary_with_unvisited_slot(Some(SchedulingCutoff::for_test(3)), &mut string_table);

    // The stopped graph is a valid retained result: the cutoff record proves the unvisited slot is
    // intentional, while the diagnosed module keeps its authoritative batch.
    let frontend = ProjectFrontendCompilation::new(
        boundary,
        CompletedSourcePackageRegistry::new(),
        ResourceInputRegistry::new(),
        Vec::new(),
        synthetic_source_root(),
    )
    .expect("an intentionally incomplete graph is a valid check result");
    assert!(frontend.has_diagnosed_or_blocked());

    // Skipped slots satisfy nothing: no interface, no artefact and no success-only compilation.
    assert!(
        frontend
            .project
            .modules
            .normal_interface(ModuleId::from_index(2))
            .expect("slot lookup should resolve")
            .is_none()
    );
    let successful = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .map(|artifact| {
            artifact
                .normal_interface
                .as_ref()
                .expect("the successful artefact carries its normal facade")
                .module_origin
                .logical_module_path()
                .to_owned()
        })
        .collect::<Vec<_>>();
    assert_eq!(successful, vec!["success".to_owned()]);
    let error = match ProjectCompilation::from_frontend(frontend) {
        Ok(_) => panic!("a stopped graph must never become a linkable project"),
        Err(ProjectAssemblyError::Infrastructure(error)) => error,
        Err(
            ProjectAssemblyError::Diagnostic { .. } | ProjectAssemblyError::MissingRootSlots { .. },
        ) => {
            panic!("a stopped graph rejection must remain infrastructure")
        }
    };
    assert!(
        error.message.contains("project scheduling cutoff"),
        "the success-only gate must name the cutoff: {error:?}"
    );
}

#[test]
fn cutoff_boundary_without_unvisited_slots_is_valid_but_never_success() {
    let _path_fork = PathInternerFork::empty();
    // A command can also stop after skipping check-only units, which own no graph slot. The
    // canonical graph is complete then, but the request is still not linkable success.
    let boundary = test_graph_boundary(
        vec![minimal_lane_module(PathBuf::from("single.moth"), true)],
        "test",
        "single",
    );
    let mut boundary = boundary;
    boundary.scheduling_cutoff = Some(SchedulingCutoff::for_test(1));
    boundary
        .validate_invariants()
        .expect("a cutoff record is valid without unvisited slots");
    assert!(boundary.require_all_successful().is_err());
}

#[test]
fn boundary_validation_rejects_cutoff_without_a_returned_error() {
    let _path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let boundary =
        boundary_with_unvisited_slot(Some(SchedulingCutoff::for_test(0)), &mut string_table);
    let error = boundary
        .validate_invariants()
        .expect_err("a cutoff record must follow a real returned user error");
    assert!(
        error
            .message
            .contains("before returning any primary user error")
    );
}

#[test]
fn unvisited_slot_without_cutoff_record_is_rejected() {
    let _path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let boundary = boundary_with_unvisited_slot(None, &mut string_table);
    // Only a request-level cutoff record may explain an unvisited slot; without one the graph is
    // still unfinished and boundary validation rejects it.
    let error = boundary
        .validate_invariants()
        .expect_err("an unrecorded unvisited slot is still an internal error");
    assert!(error.message.contains("never reached a completed outcome"));
}
