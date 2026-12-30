use super::super::create_project_modules_tests::{diagnosed_reports, successful_compilation_value};
use super::*;
use crate::builder_surface::package_metadata::PackageSetMembership;
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::families::imports::{
    ExternalJsBindingShape, InvalidExternalModuleView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage;
use crate::compiler_frontend::compiler_messages::render::terminal;
use crate::compiler_frontend::external_packages::{ExternalNumericContract, ExternalSuspension};
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
use moth_lexical::numeric::fixed_scalar::FixedScalar;
fn fresh_warning_owner() -> BoundaryAccumulator {
    BoundaryAccumulator::with_root_string_table(StringTable::new())
}

fn build_html_backend(
    builder: &crate::projects::html_project::html_project_builder::HtmlProjectBuilder,
    compilation: crate::build_system::build::ProjectCompilation,
    config: &Config,
    profile: crate::build_system::BuildProfile,
    warning_owner: &mut BoundaryAccumulator,
) -> Result<
    crate::build_system::build::Project,
    crate::build_system::build::BackendInvocationFailure<std::convert::Infallible>,
> {
    let mut backend_context =
        crate::build_system::backend_build_context::BackendBuildContext::new(warning_owner);
    builder.build_backend(compilation, config, profile, &[], &mut backend_context)
}
#[derive(Debug)]
struct DummyJsImportProvider {
    calls: Arc<AtomicUsize>,
}

impl DummyJsImportProvider {
    fn with_counter(calls: Arc<AtomicUsize>) -> Arc<Self> {
        Arc::new(Self { calls })
    }
}

impl ExternalImportProvider for DummyJsImportProvider {
    fn kind(&self) -> ExternalImportProviderKind {
        ExternalImportProviderKind::new("dummy-js")
    }

    fn supported_extensions(&self) -> &[ExternalFileExtension] {
        static SUPPORTED_EXTENSIONS: std::sync::OnceLock<Vec<ExternalFileExtension>> =
            std::sync::OnceLock::new();
        SUPPORTED_EXTENSIONS
            .get_or_init(|| vec![ExternalFileExtension::from("js")])
            .as_slice()
    }

    fn resolve_external_import(
        &self,
        request: ExternalImportRequest,
        context: &mut ExternalImportProviderContext,
    ) -> Result<Option<ResolvedExternalImport>, PreparedFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);

        let package_path = dummy_package_path(&request.canonical_source_path);
        let package_id = register_dummy_package(context, package_path)?;
        let widget_type_id = register_dummy_widget_type(context, package_id)?;
        let draw_function_id = register_dummy_draw_function(context, package_id)?;
        let make_widget_function_id =
            register_dummy_make_widget_function(context, package_id, widget_type_id)?;
        let use_widget_function_id =
            register_dummy_use_widget_function(context, package_id, widget_type_id)?;

        Ok(Some(ResolvedExternalImport {
            package_id,
            exported_types: vec![widget_type_id],
            exported_free_functions: vec![
                draw_function_id,
                make_widget_function_id,
                use_widget_function_id,
            ],
            runtime_asset: None,
            required_runtime_imports: Vec::new(),
        }))
    }
}

fn dummy_package_path(canonical_source_path: &Path) -> String {
    let sanitized = canonical_source_path
        .to_string_lossy()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();

    format!("@test/provider/{sanitized}")
}

fn register_dummy_package(
    context: &mut ExternalImportProviderContext,
    package_path: String,
) -> Result<crate::compiler_frontend::external_packages::ExternalPackageId, PreparedFailure> {
    context
        .package_registry
        .register_package(
            package_path,
            crate::builder_surface::PackageOrigin::ProjectLocal,
        )
        .map_err(provider_error_to_failure)
}

/// Build one JS runtime asset fixture whose origin carries a stable provider owner.
fn fixture_dummy_js_runtime_asset(canonical_source_path: PathBuf) -> RuntimeAssetIdentity {
    let owner = StableResourceOwnerId::Provider(StableProviderResourceOwnerId::new(
        "html-js",
        StablePackageIdentity::binding(PackageOrigin::ProjectLocal, "@test/fixtures"),
    ));

    RuntimeAssetIdentity {
        origin: StableResourceOriginId::new(
            owner,
            PortableResourcePath::from_relative_logical_path(std::path::Path::new(
                "_moth/js/fixture.js",
            ))
            .expect("fixture asset logical path should be valid"),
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

fn register_dummy_widget_type(
    context: &mut ExternalImportProviderContext,
    package_id: crate::compiler_frontend::external_packages::ExternalPackageId,
) -> Result<ExternalTypeId, PreparedFailure> {
    context
        .package_registry
        .register_external_type(
            package_id,
            ExternalTypeSpec {
                name: "Widget".to_owned(),
                abi_type: ExternalAbiType::Handle,
            },
        )
        .map_err(provider_error_to_failure)
}

fn register_dummy_draw_function(
    context: &mut ExternalImportProviderContext,
    package_id: crate::compiler_frontend::external_packages::ExternalPackageId,
) -> Result<ExternalFunctionId, PreparedFailure> {
    context
        .package_registry
        .register_external_function(
            package_id,
            ExternalFunctionSpec {
                name: "draw".to_owned(),
                parameters: Vec::new(),
                return_contract: external_returns(
                    vec![ExternalReturnSlot::fresh(
                        crate::compiler_frontend::external_packages::ExternalSignatureType::Abi(
                            ExternalAbiType::Fixed(FixedScalar::I32),
                        ),
                    )],
                    None,
                ),
                const_eval: None,
                numeric_contract: ExternalNumericContract::Unknown,
                suspension: ExternalSuspension::Unknown,
                lowerings: ExternalFunctionLowerings::default(),
            },
        )
        .map_err(provider_error_to_failure)
}

fn register_dummy_make_widget_function(
    context: &mut ExternalImportProviderContext,
    package_id: crate::compiler_frontend::external_packages::ExternalPackageId,
    widget_type_id: ExternalTypeId,
) -> Result<ExternalFunctionId, PreparedFailure> {
    context
        .package_registry
        .register_external_function(
            package_id,
            ExternalFunctionSpec {
                name: "make_widget".to_owned(),
                parameters: Vec::new(),
                return_contract: external_returns(
                    vec![ExternalReturnSlot::fresh(ExternalSignatureType::External(
                        widget_type_id,
                    ))],
                    None,
                ),
                const_eval: None,
                numeric_contract: ExternalNumericContract::Unknown,
                suspension: ExternalSuspension::Unknown,
                lowerings: ExternalFunctionLowerings::default(),
            },
        )
        .map_err(provider_error_to_failure)
}

fn register_dummy_use_widget_function(
    context: &mut ExternalImportProviderContext,
    package_id: crate::compiler_frontend::external_packages::ExternalPackageId,
    widget_type_id: ExternalTypeId,
) -> Result<ExternalFunctionId, PreparedFailure> {
    context
        .package_registry
        .register_external_function(
            package_id,
            ExternalFunctionSpec {
                name: "use_widget".to_owned(),
                parameters: vec![
                    crate::compiler_frontend::external_packages::ExternalParameter {
                        language_type: ExternalSignatureType::External(widget_type_id),
                        access_kind: ExternalAccessKind::Shared,
                    },
                ],
                return_contract: external_returns(
                    vec![ExternalReturnSlot::fresh(
                        crate::compiler_frontend::external_packages::ExternalSignatureType::Abi(
                            ExternalAbiType::Fixed(FixedScalar::I32),
                        ),
                    )],
                    None,
                ),
                const_eval: None,
                numeric_contract: ExternalNumericContract::Unknown,
                suspension: ExternalSuspension::Unknown,
                lowerings: ExternalFunctionLowerings::default(),
            },
        )
        .map_err(provider_error_to_failure)
}

fn provider_error_to_failure(
    error: crate::compiler_frontend::external_packages::ExternalRegistrationError,
) -> PreparedFailure {
    match error {
        crate::compiler_frontend::external_packages::ExternalRegistrationError::Infrastructure(
            failure,
        ) => failure.into(),
        crate::compiler_frontend::external_packages::ExternalRegistrationError::InvalidDefinition(
            message,
        ) => panic!("dummy provider package definition was rejected: {message}"),
    }
}

fn builder_surface_with_dummy_js_provider(calls: Arc<AtomicUsize>) -> BuilderSurface {
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    frontend_surface
        .external_import_providers
        .register(DummyJsImportProvider::with_counter(calls));
    frontend_surface
}

fn module_contains_external_call(
    module: &crate::compiler_frontend::module_compilation::Module,
) -> bool {
    module.executable.hir.blocks.iter().any(|block| {
        block.statements.iter().any(|statement| {
            matches!(
                &statement.kind,
                HirStatementKind::Call {
                    target: CallTarget::External(_),
                    ..
                }
            )
        }) || matches!(
            &block.terminator,
            HirTerminator::Invoke {
                operation: HirFallibleOperation::Call {
                    target: CallTarget::External(_),
                    ..
                },
                ..
            }
        )
    })
}

fn module_contains_external_module_export(
    module: &crate::compiler_frontend::module_compilation::Module,
    export_name: &str,
) -> bool {
    module.executable.hir.blocks.iter().any(|block| {
        let statement_calls =
            block
                .statements
                .iter()
                .filter_map(|statement| match &statement.kind {
                    HirStatementKind::Call {
                        target: CallTarget::External(function_id),
                        ..
                    } => Some(*function_id),
                    _ => None,
                });
        let invoked_function = match &block.terminator {
            HirTerminator::Invoke {
                operation:
                    HirFallibleOperation::Call {
                        target: CallTarget::External(function_id),
                        ..
                    },
                ..
            } => Some(*function_id),
            _ => None,
        };
        statement_calls.chain(invoked_function).any(|function_id| {
            module
                .link_facts
                .external_package_registry
                .get_function_by_id(function_id)
                .and_then(|definition| definition.lowerings.js.as_ref())
                .is_some_and(|lowering| {
                    matches!(
                        lowering,
                        ExternalJsLowering::ExternalModuleExport { export_name: registered }
                            if registered == export_name
                    )
                })
        })
    })
}
// -------------------------
//  Provider metadata carry
// -------------------------

#[derive(Debug)]
struct DummyJsImportProviderWithLowering {
    calls: Arc<AtomicUsize>,
}

impl DummyJsImportProviderWithLowering {
    fn with_counter(calls: Arc<AtomicUsize>) -> Arc<Self> {
        Arc::new(Self { calls })
    }
}

impl ExternalImportProvider for DummyJsImportProviderWithLowering {
    fn kind(&self) -> ExternalImportProviderKind {
        ExternalImportProviderKind::new("dummy-js-with-lowering")
    }

    fn supported_extensions(&self) -> &[ExternalFileExtension] {
        static SUPPORTED_EXTENSIONS: std::sync::OnceLock<Vec<ExternalFileExtension>> =
            std::sync::OnceLock::new();
        SUPPORTED_EXTENSIONS
            .get_or_init(|| vec![ExternalFileExtension::from("js")])
            .as_slice()
    }

    fn resolve_external_import(
        &self,
        request: ExternalImportRequest,
        context: &mut ExternalImportProviderContext,
    ) -> Result<Option<ResolvedExternalImport>, PreparedFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);

        let package_path = dummy_package_path(&request.canonical_source_path);
        let package_id = register_dummy_package(context, package_path)?;
        let draw_function_id = register_dummy_draw_function_with_js_lowering(context, package_id)?;

        Ok(Some(ResolvedExternalImport {
            package_id,
            exported_types: Vec::new(),
            exported_free_functions: vec![draw_function_id],
            runtime_asset: Some(fixture_dummy_js_runtime_asset(
                request.canonical_source_path.clone(),
            )),
            required_runtime_imports: Vec::new(),
        }))
    }
}

fn register_dummy_draw_function_with_js_lowering(
    context: &mut ExternalImportProviderContext,
    package_id: crate::compiler_frontend::external_packages::ExternalPackageId,
) -> Result<ExternalFunctionId, PreparedFailure> {
    context
        .package_registry
        .register_external_function(
            package_id,
            ExternalFunctionSpec {
                name: "draw".to_owned(),
                parameters: Vec::new(),
                return_contract: external_returns(
                    vec![ExternalReturnSlot::fresh(
                        crate::compiler_frontend::external_packages::ExternalSignatureType::Abi(
                            ExternalAbiType::Fixed(FixedScalar::I32),
                        ),
                    )],
                    None,
                ),
                const_eval: None,
                numeric_contract: ExternalNumericContract::Unknown,
                suspension: ExternalSuspension::Unknown,
                lowerings: ExternalFunctionLowerings {
                    js: Some(ExternalJsLowering::RuntimeFunction("draw".to_owned())),
                },
            },
        )
        .map_err(provider_error_to_failure)
}

fn builder_surface_with_dummy_js_provider_with_lowering(calls: Arc<AtomicUsize>) -> BuilderSurface {
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    frontend_surface
        .external_import_providers
        .register(DummyJsImportProviderWithLowering::with_counter(calls));
    frontend_surface
}
#[test]
fn provider_created_package_registry_survives_into_module() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@drawing.js draw\nvalue = draw()\n",
    )
    .expect("should write page");
    fs::write(dir.join("drawing.js"), "export function draw() {}\n").expect("should write js");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let calls = Arc::new(AtomicUsize::new(0));
    let mut frontend_surface =
        builder_surface_with_dummy_js_provider_with_lowering(Arc::clone(&calls));

    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    let module = modules
        .successful_module_views()
        .next()
        .expect("expected one module");

    assert!(
        !module.link_facts.external_import_candidates.is_empty(),
        "module should carry provider external imports"
    );

    for import in &module.link_facts.external_import_candidates {
        let package = module
            .link_facts
            .external_package_registry
            .get_package_by_id(import.package_id)
            .expect(
                "package referenced by external_import_candidates should exist in module registry",
            );
        assert_eq!(
            package.metadata,
            crate::builder_surface::PackageMetadata::binding(
                crate::builder_surface::PackageOrigin::ProjectLocal
            ),
            "provider package should be ProjectLocal"
        );
    }
}

#[test]
fn reexported_js_final_calls_retain_provider_runtime_candidate() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("should create temp dir");
    let dir = temp.path().to_path_buf();
    fs::create_dir(dir.join("components")).expect("should create components directory");
    fs::write(
        dir.join("@config.moth"),
        "[in project_name:js_reexport_probe]\n",
    )
    .expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@components animate_canvas, observed\nanimate_canvas(\"canvas\")\n$runtime\n[:[observed()]]\n",
    )
    .expect("should write page");
    fs::write(
        dir.join("components/@mod.moth"),
        "$export\n@background-animation.js animate_canvas, observed\n",
    )
    .expect("should write facade");
    fs::write(
        dir.join("components/background-animation.js"),
        "/** @moth.sig animate_canvas {canvas_id String} */\nexport function animate_canvas(canvas_id) {}\n/** @moth.sig observed {-> String} */\nexport function observed() { return \"canvas:1\"; }\n",
    )
    .expect("should write provider");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let mut frontend_surface = builder_surface_with_html_js_provider();
    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    let components = modules
        .successful_module_views()
        .find(|module| {
            module
                .link_facts
                .external_import_candidates
                .iter()
                .any(|candidate| candidate.runtime_asset.is_some())
        })
        .expect("export-only components artifact should retain its provider candidate");
    let provider_candidate = components
        .link_facts
        .external_import_candidates
        .iter()
        .find(|candidate| candidate.runtime_asset.is_some())
        .expect("components should retain the provider runtime asset");
    let asset = provider_candidate
        .runtime_asset
        .as_ref()
        .expect("selected provider candidate has an asset");
    assert_eq!(
        asset.canonical_source_path,
        dir.join("components/background-animation.js")
            .canonicalize()
            .expect("provider source should exist"),
    );
    assert_eq!(asset.asset_kind, "js");

    let page = modules
        .successful_module_views()
        .find(|module| {
            module
                .metadata
                .entry
                .as_ref()
                .is_some_and(|entry| entry.entry_point.ends_with("@entry.moth"))
        })
        .expect("calling page artifact should exist");
    let start = page
        .executable
        .hir
        .start_function
        .expect("page should have executable root");
    let calls =
        crate::compiler_frontend::hir::reachability::collect_reachability_from_function_link_facts(
            &page.link_facts.functions,
            &[start],
        )
        .expect("final page call facts should be valid")
        .reachable_external_calls;
    assert_eq!(
        calls.len(),
        2,
        "both re-exported calls must survive lowering"
    );
    for call in calls {
        let registry = &page.link_facts.external_package_registry;
        assert!(
            registry.get_function_by_id(call.function_id).is_some(),
            "final external callable must be registered",
        );
        let package_id = registry
            .resolve_function_package_id(call.function_id)
            .expect("final external callable must have a registered owner");
        assert_eq!(package_id, provider_candidate.package_id);
        assert!(
            page.link_facts
                .external_package_registry
                .get_package_by_id(package_id)
                .is_some(),
            "final callable owner must be registered",
        );
    }
    assert!(
        page.link_facts
            .external_import_candidates
            .iter()
            .any(
                |candidate| candidate.package_id == provider_candidate.package_id
                    && candidate
                        .runtime_asset
                        .as_ref()
                        .is_some_and(|page_asset| page_asset.origin == asset.origin
                            && page_asset.asset_kind == asset.asset_kind
                            && page_asset.canonical_source_path == asset.canonical_source_path)
            ),
        "first lost fact: final page external calls demand the registered provider package, but its runtime candidate is absent",
    );
}

#[test]
fn provider_runtime_assets_deduped_for_repeated_imports() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@drawing.js draw\n@other run\nvalue = draw()\nother_value = run()\n",
    )
    .expect("should write entry");
    fs::write(
        dir.join("other.moth"),
        "@drawing.js draw as render\nrun {  -> I32:\n    return render()\n}\n",
    )
    .expect("should write helper");
    fs::write(dir.join("drawing.js"), "export function draw() {}\n").expect("should write js");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let calls = Arc::new(AtomicUsize::new(0));
    let mut frontend_surface =
        builder_surface_with_dummy_js_provider_with_lowering(Arc::clone(&calls));

    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    let module = modules
        .successful_module_views()
        .next()
        .expect("expected one module");

    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "same canonical JS file should be resolved through the provider cache once"
    );
    assert_eq!(
        module.link_facts.external_import_candidates.len(),
        1,
        "same JS file imported twice should produce one deduped module external import"
    );
    assert!(
        module.link_facts.external_import_candidates[0]
            .runtime_asset
            .is_some(),
        "deduped import should carry runtime asset"
    );
}

#[test]
fn entry_runtime_metadata_ignores_unreachable_external_calls() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(dir.join("@entry.moth"), "@other run\nvalue = 1\n").expect("should write entry");
    fs::write(
        dir.join("other.moth"),
        "@drawing.js get_number\nrun {  -> I32, Error!:\n    return get_number()!\n}\n",
    )
    .expect("should write helper source");
    fs::write(
        dir.join("drawing.js"),
        "import { mothOk } from \"@moth/runtime\";\n/**\n * @moth.sig get_number {-> I32, Error!}\n */\nexport function getNumber() { return mothOk(7); }\n",
    )
    .expect("should write js");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let mut frontend_surface = builder_surface_with_html_js_provider();

    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    let module = modules
        .successful_module_views()
        .next()
        .expect("expected one module");
    assert!(
        module_contains_external_module_export(module, "getNumber"),
        "HIR should keep the unreachable function body and provider package metadata"
    );
    assert!(
        !module.link_facts.external_import_candidates.is_empty(),
        "module link facts should retain provider candidates independently of entry reachability"
    );
    let project_compilation = ProjectCompilation::from_frontend(modules)
        .expect("compiled module should assemble an entry");
    let entries = project_compilation.entries();
    assert_eq!(
        entries.len(),
        1,
        "top-level runtime work should create one entry"
    );
    assert!(
        entries[0].external_imports.is_empty(),
        "entry runtime metadata should exclude packages used only by unreachable functions"
    );
    let entry = entries[0].clone();
    let selection = entry.reachability.backend_selection();
    let start_function_id = entry
        .module
        .executable
        .hir
        .start_function
        .expect("entry module should have start");
    let start_entry_block = entry
        .module
        .executable
        .hir
        .functions
        .iter()
        .find(|function| function.id == start_function_id)
        .expect("entry start function should exist")
        .entry;
    assert_eq!(selection.function_count(), 1);
    assert!(selection.contains_function(start_function_id));
    assert_eq!(
        selection.blocks_for_function(start_function_id),
        Some(&[start_entry_block][..])
    );
}

#[test]
fn entry_runtime_metadata_ignores_unused_web_canvas_binding() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@core/html canvas\ncanvas_markup #= canvas\nvalue = 1\n",
    )
    .expect("should write page");

    let mut config = Config::new(dir.clone());
    let builder = crate::projects::html_project::html_project_builder::HtmlProjectBuilder::new();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut frontend_surface = builder.frontend_surface();
    let canvas_package_id = frontend_surface
        .binding_packages
        .resolve_package_id("@builder/web/canvas")
        .expect("@builder/web/canvas should be registered for HTML projects");
    let mut warning_owner = fresh_warning_owner();

    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    let module = modules
        .successful_module_views()
        .next()
        .expect("expected one module");
    assert!(
        module
            .link_facts
            .external_package_registry
            .get_package_by_id(canvas_package_id)
            .is_some(),
        "the external package registry should stay fully populated"
    );
    assert!(
        module
            .link_facts
            .external_import_candidates
            .iter()
            .any(|import| import.package_id == canvas_package_id),
        "module link facts should retain the available @builder/web/canvas runtime candidate"
    );
    let project_compilation = ProjectCompilation::from_frontend(modules)
        .expect("compiled module should assemble an entry");
    let entries = project_compilation.entries();
    assert_eq!(
        entries.len(),
        1,
        "top-level runtime work should create one entry"
    );
    assert!(
        entries[0]
            .external_imports
            .iter()
            .all(|import| import.package_id != canvas_package_id),
        "entry runtime metadata should exclude the unused @builder/web/canvas binding for pure @core/html markup"
    );
}

#[test]
fn provider_backed_import_with_js_lowering_passes_html_build() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@drawing.js draw\nvalue = draw()\n",
    )
    .expect("should write page");
    fs::write(dir.join("drawing.js"), "export function draw() {}\n").expect("should write js");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let calls = Arc::new(AtomicUsize::new(0));
    let mut frontend_surface =
        builder_surface_with_dummy_js_provider_with_lowering(Arc::clone(&calls));

    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    let builder = crate::projects::html_project::html_project_builder::HtmlProjectBuilder::new();
    let project_compilation =
        crate::build_system::build::ProjectCompilation::from_frontend(modules)
            .expect("compiled modules should assemble entries");
    let project = build_html_backend(
        &builder,
        project_compilation,
        &config,
        crate::build_system::BuildProfile::Dev,
        &mut warning_owner,
    )
    .expect("HTML build should succeed with module-owned registry");

    assert!(
        !project.output_files.is_empty(),
        "HTML build should produce output files"
    );
}

#[cfg(feature = "timers")]
#[test]
fn linked_module_js_lowering_is_observed_separately() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let package_root = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@builder/test/phase6helper helper\nvalue = helper()\n",
    )
    .expect("should write page");
    fs::write(
        package_root.join("@package.moth"),
        "$export\nhelper {  -> I32:\n    return 7\n}\n",
    )
    .expect("should write package module");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    frontend_surface
        .source_packages
        .register_filesystem_root(
            "builder/test/phase6helper",
            package_root.clone(),
            PackageOrigin::Builder,
        )
        .expect("test source root should register");

    let timing_session =
        crate::timing::start_benchmark_collection(true).expect("timing session should start");
    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));
    let builder = crate::projects::html_project::html_project_builder::HtmlProjectBuilder::new();
    let project_compilation =
        crate::build_system::build::ProjectCompilation::from_frontend(modules)
            .expect("compiled modules should assemble entries");
    let project = build_html_backend(
        &builder,
        project_compilation,
        &config,
        crate::build_system::BuildProfile::Dev,
        &mut warning_owner,
    )
    .expect("HTML build should succeed with module-owned registry");
    let snapshot = timing_session.finish();
    drop(project);

    assert!(
        snapshot.timings.iter().any(|aggregate| {
            aggregate.metric.descriptor().stable_name == "backend.js.lower_linked"
                && aggregate.samples > 0
        }),
        "linked-module JS lowering must be observed separately from entry lowering"
    );
    assert!(
        snapshot.timings.iter().any(|aggregate| {
            aggregate.metric.descriptor().stable_name == "backend.js.lower_entry"
                && aggregate.samples > 0
        }),
        "entry-module JS lowering must remain observed"
    );
}
#[test]
fn provider_backed_direct_selection_compiles_and_reuses_cache() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@drawing.js draw as render\n@other run\nvalue = render()\nother_value = run()\n",
    )
    .expect("should write page");
    fs::write(
        dir.join("other.moth"),
        "@drawing.js draw as render_again\nrun {  -> I32:\n    return render_again()\n}\n",
    )
    .expect("should write helper source");
    fs::write(dir.join("drawing.js"), "export function draw() {}\n").expect("should write js");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let calls = Arc::new(AtomicUsize::new(0));
    let mut frontend_surface = builder_surface_with_dummy_js_provider(Arc::clone(&calls));

    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "same canonical JS file should be resolved through the provider once"
    );
    assert!(
        modules
            .successful_module_views()
            .any(module_contains_external_call),
        "HIR should lower provider-backed direct-selection calls to external function IDs"
    );
}

#[test]
fn provider_backed_namespace_binding_exposes_function_and_type_members() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@drawing.js as drawing\nwidget drawing.Widget = drawing.make_widget()\nvalue = drawing.draw()\n",
    )
    .expect("should write page");
    fs::write(dir.join("drawing.js"), "export function draw() {}\n").expect("should write js");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let calls = Arc::new(AtomicUsize::new(0));
    let mut frontend_surface = builder_surface_with_dummy_js_provider(Arc::clone(&calls));

    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "namespace binding should resolve the JS file once"
    );
    assert!(
        modules
            .successful_module_views()
            .any(module_contains_external_call),
        "namespace member calls should lower to external function IDs"
    );
}

#[test]
fn provider_backed_same_bare_name_from_different_directories_gets_distinct_packages() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();
    fs::create_dir_all(dir.join("a")).expect("should create a dir");
    fs::create_dir_all(dir.join("b")).expect("should create b dir");
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@a/use run_a\n@b/use run_b\nvalue_a = run_a()\nvalue_b = run_b()\n",
    )
    .expect("should write page");
    fs::write(
        dir.join("a/use.moth"),
        "@a/helper.js draw as draw_a\nrun_a {  -> I32:\n    return draw_a()\n}\n",
    )
    .expect("should write a source");
    fs::write(
        dir.join("b/use.moth"),
        "@b/helper.js draw as draw_b\nrun_b {  -> I32:\n    return draw_b()\n}\n",
    )
    .expect("should write b source");
    fs::write(dir.join("a/helper.js"), "export function draw() {}\n").expect("should write a js");
    fs::write(dir.join("b/helper.js"), "export function draw() {}\n").expect("should write b js");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let calls = Arc::new(AtomicUsize::new(0));
    let mut frontend_surface = builder_surface_with_dummy_js_provider(Arc::clone(&calls));

    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "different canonical JS files with the same basename should get separate provider results"
    );
    assert!(
        modules
            .successful_module_views()
            .any(module_contains_external_call),
        "calls through both provider-created packages should lower to external IDs"
    );
}

#[test]
fn provider_backed_opaque_type_passes_to_same_package_function() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@drawing.js make_widget, use_widget\nwidget = make_widget()\nvalue = use_widget(widget)\n",
    )
    .expect("should write page");
    fs::write(dir.join("drawing.js"), "export function draw() {}\n").expect("should write js");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let calls = Arc::new(AtomicUsize::new(0));
    let mut frontend_surface = builder_surface_with_dummy_js_provider(Arc::clone(&calls));

    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    assert!(
        modules
            .successful_module_views()
            .any(module_contains_external_call),
        "HIR should contain external calls for make_widget and use_widget"
    );
}

#[test]
fn provider_backed_opaque_type_from_different_package_is_rejected() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();
    fs::create_dir_all(dir.join("a")).expect("should create a dir");
    fs::create_dir_all(dir.join("b")).expect("should create b dir");
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@a/drawing.js make_widget\n@b/drawing.js use_widget\nwidget = make_widget()\nvalue = use_widget(widget)\n",
    )
    .expect("should write page");
    fs::write(dir.join("a/drawing.js"), "export function draw() {}\n").expect("should write a js");
    fs::write(dir.join("b/drawing.js"), "export function draw() {}\n").expect("should write b js");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let calls = Arc::new(AtomicUsize::new(0));
    let mut frontend_surface = builder_surface_with_dummy_js_provider(Arc::clone(&calls));

    let result = compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    );
    let reports = diagnosed_reports(&result);
    assert!(
        reports
            .iter_severity(DiagnosticSeverity::Error)
            .any(|(_, view)| view.descriptor().code == "MOTH-TYPE-0001"),
        "expected type mismatch diagnostic for cross-package opaque type"
    );
}

#[test]
fn directory_project_rejects_retired_entry_root() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    // The selected directory is the source root; an authored entry_root must be rejected
    // with a migration diagnostic instead of selecting a second root.
    fs::write(
        dir.join("@config.moth"),
        "[in project_name:docs]\n[in entry_root:nonexistent]\n",
    )
    .expect("should write config");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut string_table = StringTable::new();

    let config_path = dir.join("@config.moth");
    let frontend_surface = crate::builder_surface::BuilderSurface::with_mandatory_core();
    let build_config_inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    let services = crate::build_system::project_config::ProjectConfigParseServices {
        style_directives: &style_directives,
        frontend_surface: &frontend_surface,
        build_config_inputs: &build_config_inputs,
    };
    let mut source_files = Some(
        crate::compiler_frontend::source::SourceDatabaseBuilder::new(
            crate::compiler_frontend::source::SourceDatabase::empty(),
        ),
    );
    let parse_result = crate::build_system::project_config::compile_project_config_file(
        &mut config,
        &config_path,
        &services,
        &mut source_files,
        &mut string_table,
    );
    assert!(
        matches!(
            parse_result,
            Err(crate::build_system::project_config::ProjectConfigFailure::Prepared(_))
                | Err(crate::build_system::project_config::ProjectConfigFailure::Diagnosed(_))
        ),
        "an authored entry_root must be rejected"
    );
}

// ── Real HTML JS provider tests ───────────────────────────────────────────────

fn builder_surface_with_html_js_provider() -> BuilderSurface {
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    frontend_surface
        .external_import_providers
        .register(std::sync::Arc::new(
            crate::projects::html_project::external_js::js_import_provider::JsExternalImportProvider::new(),
        ));
    frontend_surface
}

#[test]
fn package_local_provider_asset_carries_boundary_membership() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();

    for (prefix, membership) in [
        (
            "builder/test/shipped_provider",
            PackageSetMembership::CompilerShipped,
        ),
        (
            "builder/test/ordinary_provider",
            PackageSetMembership::Ordinary,
        ),
    ] {
        let project = tempfile::tempdir().expect("should create project temp dir");
        let package = tempfile::tempdir().expect("should create package temp dir");
        let dir = project.path().to_path_buf();
        let package_root = package.path().to_path_buf();

        fs::write(dir.join("@config.moth"), "[in project_name:docs]\n")
            .expect("should write config");
        fs::write(
            dir.join("@entry.moth"),
            format!("@{prefix} helper\nvalue = helper()\n"),
        )
        .expect("should write page");
        fs::write(
            package_root.join("@package.moth"),
            "@drawing.js draw as render\n$export\nhelper {  -> I32:\n    return render()\n}\n",
        )
        .expect("should write package facade");
        let js_path = package_root.join("drawing.js");
        fs::write(
            &js_path,
            "/**\n * @moth.sig draw {-> I32}\n */\nexport function draw() { return 1; }\n",
        )
        .expect("should write package-local JS");

        let mut config = Config::new(dir);
        let style_directives = StyleDirectiveRegistry::built_ins();
        let mut warning_owner = fresh_warning_owner();
        let mut frontend_surface = builder_surface_with_html_js_provider();
        match membership {
            PackageSetMembership::CompilerShipped => frontend_surface
                .source_packages
                .register_compiler_shipped_filesystem_root(
                    prefix,
                    package_root,
                    PackageOrigin::Builder,
                )
                .expect("test shipped source root should register"),
            PackageSetMembership::Ordinary => frontend_surface
                .source_packages
                .register_filesystem_root(prefix, package_root, PackageOrigin::Builder)
                .expect("test ordinary source root should register"),
        }

        let modules = successful_compilation_value(compile_project_frontend(
            &mut config,
            None,
            &style_directives,
            &mut frontend_surface,
            &mut warning_owner,
        ));
        let canonical_js =
            fs::canonicalize(&js_path).expect("package-local JS should canonicalize");
        let asset = modules
            .successful_module_views()
            .flat_map(|module| module.link_facts.external_import_candidates.iter())
            .filter_map(|candidate| candidate.runtime_asset.as_ref())
            .find(|asset| asset.canonical_source_path == canonical_js)
            .unwrap_or_else(|| {
                panic!("package-local provider asset for {prefix:?} should be retained")
            });
        assert_eq!(
            asset.package_set_membership, membership,
            "provider admission must stamp the owning package boundary's membership for {prefix:?}"
        );
    }
}

#[test]
fn external_import_candidates_stay_with_their_project_or_registered_package() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let project = tempfile::tempdir().expect("should create project temp dir");
    let package = tempfile::tempdir().expect("should create package temp dir");
    let package_prefix = "builder/test/scoped_provider";

    fs::write(
        project.path().join("@config.moth"),
        "[in project_name:docs]\n",
    )
    .expect("should write config");
    fs::write(
        project.path().join("@entry.moth"),
        format!("@{package_prefix} helper\n@provider render_project\nvalue = render_project()\n"),
    )
    .expect("should write project entry");
    // Both provider clauses establish availability without adding an executable JS call.
    fs::write(
        project.path().join("provider.moth"),
        "@project_asset.js draw\nrender_project {  -> I32:\n    return 1\n}\n",
    )
    .expect("should write project helper");
    fs::write(
        package.path().join("@package.moth"),
        "@provider render_package\n$export\nhelper {  -> I32:\n    return render_package()\n}\n",
    )
    .expect("should write package facade");
    fs::write(
        package.path().join("provider.moth"),
        "@package_asset.js draw\nrender_package {  -> I32:\n    return 2\n}\n",
    )
    .expect("should write package helper");

    let project_asset = project.path().join("project_asset.js");
    let package_asset = package.path().join("package_asset.js");
    for path in [&project_asset, &package_asset] {
        fs::write(
            path,
            "/**\n * @moth.sig draw {-> I32}\n */\nexport function draw() { return 1; }\n",
        )
        .expect("should write annotated JavaScript");
    }

    let mut config = Config::new(project.path().to_path_buf());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let mut frontend_surface = builder_surface_with_html_js_provider();
    frontend_surface
        .source_packages
        .register_filesystem_root(
            package_prefix,
            package.path().to_path_buf(),
            PackageOrigin::Builder,
        )
        .expect("package should register");
    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));
    let package_id = modules
        .source_packages
        .by_prefix(package_prefix)
        .expect("package boundary should be published");
    let compiled_package = modules
        .source_packages
        .package(package_id)
        .expect("should find the published package boundary");

    for (boundary, expected_asset) in [
        (&modules.project, project_asset),
        (&compiled_package.boundary, package_asset),
    ] {
        let expected_asset = fs::canonicalize(expected_asset).expect("asset should canonicalize");
        let assets: Vec<_> = boundary
            .successful_module_views()
            .flat_map(|module| &module.link_facts.external_import_candidates)
            .filter_map(|candidate| candidate.runtime_asset.as_ref())
            .map(|asset| &asset.canonical_source_path)
            .collect();
        assert_eq!(assets, [&expected_asset]);
    }
}

#[test]
fn html_js_provider_namespace_binding_resolves() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@drawing.js as drawing\nvalue = drawing.draw()\n",
    )
    .expect("should write page");
    fs::write(
        dir.join("drawing.js"),
        "/**\n * @moth.sig draw {-> I32}\n */\nexport function draw() { return 1; }\n",
    )
    .expect("should write js");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let mut frontend_surface = builder_surface_with_html_js_provider();

    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    assert!(
        modules
            .successful_module_views()
            .any(|module| module_contains_external_module_export(module, "draw")),
        "HIR should preserve namespace JS call export metadata"
    );
}

#[test]
fn directory_module_external_import_candidates_are_scoped_to_owned_sources() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();
    let src = dir.join("src");
    fs::create_dir_all(src.join("first")).expect("should create first module");
    fs::create_dir_all(src.join("second")).expect("should create second module");

    fs::write(
        dir.join("@config.moth"),
        "[in project_name:docs]\n[in entry_root:src]\n",
    )
    .expect("should write config");
    fs::write(
        src.join("first/@entry.moth"),
        "@drawing.js draw\nvalue = draw()\n",
    )
    .expect("should write first module");
    fs::write(
        src.join("second/@entry.moth"),
        "@drawing.js draw\nvalue = draw()\n",
    )
    .expect("should write second module");
    fs::write(
        src.join("first/drawing.js"),
        "/**\n * @moth.sig draw {-> I32}\n */\nexport function draw() { return 1; }\n",
    )
    .expect("should write first JS provider");
    fs::write(
        src.join("second/drawing.js"),
        "/**\n * @moth.sig draw {-> I32}\n */\nexport function draw() { return 2; }\n",
    )
    .expect("should write second JS provider");

    let mut config = Config::new(src.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let mut frontend_surface = builder_surface_with_html_js_provider();

    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    let artefacts = modules
        .project
        .successful_artefacts_in_module_id_order()
        .collect::<Vec<_>>();
    assert_eq!(
        artefacts.len(),
        2,
        "expected both sibling module artefacts to compile"
    );

    let first = artefacts
        .iter()
        .find(|artefact| {
            artefact
                .module
                .metadata
                .entry
                .as_ref()
                .is_some_and(|entry| entry.entry_point.ends_with(Path::new("first/@entry.moth")))
        })
        .expect("expected first sibling module artefact");
    let second = artefacts
        .iter()
        .find(|artefact| {
            artefact
                .module
                .metadata
                .entry
                .as_ref()
                .is_some_and(|entry| entry.entry_point.ends_with(Path::new("second/@entry.moth")))
        })
        .expect("expected second sibling module artefact");

    let first_provider_package_paths = first
        .module
        .link_facts
        .external_import_candidates
        .iter()
        .filter_map(|candidate| {
            first
                .module
                .link_facts
                .external_package_registry
                .get_package_by_id(candidate.package_id)
                .map(|package| package.path.as_str())
        })
        .filter(|path| path.starts_with("@html-js/"))
        .collect::<Vec<_>>();
    assert_eq!(
        first_provider_package_paths,
        vec!["@html-js/first/drawing.js"],
        "first module should retain only its own JS provider package"
    );

    let second_provider_package_paths = second
        .module
        .link_facts
        .external_import_candidates
        .iter()
        .filter_map(|candidate| {
            second
                .module
                .link_facts
                .external_package_registry
                .get_package_by_id(candidate.package_id)
                .map(|package| package.path.as_str())
        })
        .filter(|path| path.starts_with("@html-js/"))
        .collect::<Vec<_>>();
    assert_eq!(
        second_provider_package_paths,
        vec!["@html-js/second/drawing.js"],
        "second module should retain only its own JS provider package"
    );
}

#[test]
fn directory_module_external_import_candidates_are_scoped_to_owned_sources_when_display_order_differs()
 {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();
    let src = dir.join("src");
    fs::create_dir_all(src.join("a")).expect("should create a module");
    fs::create_dir_all(src.join("a-b")).expect("should create a-b module");

    fs::write(
        dir.join("@config.moth"),
        "[in project_name:docs]\n[in entry_root:src]\n",
    )
    .expect("should write config");
    fs::write(
        src.join("a/@entry.moth"),
        "@drawing.js draw\nvalue = draw()\n",
    )
    .expect("should write a module");
    fs::write(
        src.join("a-b/@entry.moth"),
        "@drawing.js draw\nvalue = draw()\n",
    )
    .expect("should write a-b module");
    fs::write(
        src.join("a/drawing.js"),
        "/**\n * @moth.sig draw {-> I32}\n */\nexport function draw() { return 1; }\n",
    )
    .expect("should write a JS provider");
    fs::write(
        src.join("a-b/drawing.js"),
        "/**\n * @moth.sig draw {-> I32}\n */\nexport function draw() { return 2; }\n",
    )
    .expect("should write a-b JS provider");

    let mut config = Config::new(src.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let mut frontend_surface = builder_surface_with_html_js_provider();

    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    let artefacts = modules
        .project
        .successful_artefacts_in_module_id_order()
        .collect::<Vec<_>>();
    assert_eq!(
        artefacts.len(),
        2,
        "expected both sibling module artefacts to compile"
    );

    let module_a = artefacts
        .iter()
        .find(|artefact| {
            artefact
                .module
                .metadata
                .entry
                .as_ref()
                .is_some_and(|entry| entry.entry_point.ends_with(Path::new("a/@entry.moth")))
        })
        .expect("expected a sibling module artefact");
    let module_a_b = artefacts
        .iter()
        .find(|artefact| {
            artefact
                .module
                .metadata
                .entry
                .as_ref()
                .is_some_and(|entry| entry.entry_point.ends_with(Path::new("a-b/@entry.moth")))
        })
        .expect("expected a-b sibling module artefact");

    let module_a_provider_package_paths = module_a
        .module
        .link_facts
        .external_import_candidates
        .iter()
        .filter_map(|candidate| {
            module_a
                .module
                .link_facts
                .external_package_registry
                .get_package_by_id(candidate.package_id)
                .map(|package| package.path.as_str())
        })
        .filter(|path| path.starts_with("@html-js/"))
        .collect::<Vec<_>>();
    assert_eq!(
        module_a_provider_package_paths,
        vec!["@html-js/a/drawing.js"],
        "a module should retain only its own JS provider package"
    );

    let module_a_b_provider_package_paths = module_a_b
        .module
        .link_facts
        .external_import_candidates
        .iter()
        .filter_map(|candidate| {
            module_a_b
                .module
                .link_facts
                .external_package_registry
                .get_package_by_id(candidate.package_id)
                .map(|package| package.path.as_str())
        })
        .filter(|path| path.starts_with("@html-js/"))
        .collect::<Vec<_>>();
    assert_eq!(
        module_a_b_provider_package_paths,
        vec!["@html-js/a-b/drawing.js"],
        "a-b module should retain only its own JS provider package"
    );
}

/// Neither the shipped path nor the bytes of an annotated browser asset are proof.
#[test]
fn shipped_copied_and_replaced_browser_functions_remain_unknown() {
    let shipped = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/packages/builder/web/page/page.js"
    ));
    let replacement = "/** @moth.sig viewport_width {-> I32} */\n\
                       export function viewportWidth() { return 42; }\n";

    for (case, import, source) in [
        ("shipped", "@builder/web/page", None),
        ("copied", "@page.js", Some(shipped)),
        ("replaced", "@page.js", Some(replacement)),
    ] {
        let entry = format!(
            "{import} viewport_width

browser_width {{
    must NOT_SUSPEND,
    must NOT_USE_FAST_MATH,
    must NOT_FAIL -> I32
:
    return viewport_width()
}}

width = browser_width()
io.line([:width=[width]])
"
        );
        let mut files = vec![("src/@entry.moth", entry.as_str())];
        if let Some(source) = source {
            files.push(("src/page.js", source));
        }
        let result = compile_fixture_result(&files, true);
        let reports = diagnosed_reports(&result);
        let mut reasons: Vec<_> = reports
            .iter_severity(DiagnosticSeverity::Error)
            .map(|(_, view)| view.reason_key())
            .collect();
        reasons.sort_unstable();
        assert_eq!(
            reasons,
            [
                Some("invalid_source_constraint.unknown_fast_evidence"),
                Some("invalid_source_constraint.unknown_suspension"),
                Some("invalid_source_constraint.unknown_trap_evidence"),
            ],
            "{case} {import} must not acquire guarantees from its signature or implementation"
        );
    }
}

#[test]
fn html_js_provider_direct_selection_resolves() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@drawing.js draw as render\nvalue = render()\n",
    )
    .expect("should write page");
    fs::write(
        dir.join("drawing.js"),
        "/**\n * @moth.sig draw {-> I32}\n */\nexport function draw() { return 1; }\n",
    )
    .expect("should write js");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let mut frontend_surface = builder_surface_with_html_js_provider();

    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    assert!(
        modules
            .successful_module_views()
            .any(|module| module_contains_external_module_export(module, "draw")),
        "HIR should preserve direct-selection alias JS export metadata"
    );
}

#[test]
fn html_js_provider_direct_alias_for_function_and_opaque_type_resolves() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@drawing.js Widget as Canvas, draw as render\nvalue = render(1, 2)\n",
    )
    .expect("should write page");
    fs::write(
        dir.join("drawing.js"),
        "/**\n * @moth.opaque Widget\n */\n/**\n * @moth.sig draw {valid_name I32, 名称 I32 -> I32}\n */\nexport function drawShape(firstValue, secondValue) { return firstValue; }\n",
    )
    .expect("should write js");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let mut frontend_surface = builder_surface_with_html_js_provider();

    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    assert!(
        modules
            .successful_module_views()
            .any(|module| module_contains_external_module_export(module, "drawShape")),
        "HIR should retain the distinct host export for the aliased Moth function"
    );
}

#[test]
fn html_js_provider_receiver_method_in_project_local_js_rejected() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@drawing.js make_canvas, fill_rect\ncanvas ~= make_canvas()\n~canvas.fill_rect(0.0, 0.0, 1.0, 1.0)\n",
    )
    .expect("should write page");
    fs::write(
        dir.join("drawing.js"),
        "/**\n * @moth.opaque Canvas\n */\n/**\n * @moth.sig make_canvas {-> Canvas}\n */\nexport function makeCanvas() {\n    return {};\n}\n/**\n * @moth.sig fill_rect {this ~Canvas, x F64, y F64, width F64, height F64}\n */\nexport function fillRect(ctx, x, y, width, height) {}\n",
    )
    .expect("should write js with receiver-style signature");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let mut frontend_surface = builder_surface_with_html_js_provider();

    let result = compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    );
    let reports = diagnosed_reports(&result);
    assert!(
        reports.counts().errors > 0,
        "expected at least one error diagnostic for project-local JS receiver-style signature"
    );
    assert_has_diagnostic_code(&result, "MOTH-IMPORT-0022");
    let (report, view) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("expected at least one error diagnostic");
    let context = DiagnosticRenderContext::for_report(report);
    let rendered = terse::format_terse_diagnostic_view(view, context);
    assert!(
        rendered.contains("drawing.js"),
        "provider diagnostic primary path should resolve to the JS source, got: {rendered}"
    );
}

#[test]
fn html_js_provider_rejects_invalid_authored_names_before_import_binding() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for (directive, name, declaration, code) in [
        ("opaque", "bad_name", "*/", "MOTH-RULE-0021"),
        ("opaque", "When", "*/", "MOTH-RULE-0039"),
        (
            "sig",
            "badName",
            "{-> I32} */\nexport function hostName() { return 4; }",
            "MOTH-RULE-0021",
        ),
        (
            "sig",
            "_when",
            "{-> I32} */\nexport function hostName() { return 4; }",
            "MOTH-RULE-0039",
        ),
        (
            "const",
            "badName",
            "U32 */\nexport const HOST_NAME = 4;",
            "MOTH-RULE-0021",
        ),
        (
            "const",
            "_when",
            "U32 */\nexport const HOST_NAME = 4;",
            "MOTH-RULE-0039",
        ),
        (
            "param",
            "BadName",
            "I32 -> I32} */\nexport function hostIdentity(value) { return value; }",
            "MOTH-RULE-0021",
        ),
        (
            "param",
            "into",
            "I32 -> I32} */\nexport function hostIdentity(value) { return value; }",
            "MOTH-RULE-0039",
        ),
        (
            "param",
            "_INTO",
            "I32 -> I32} */\nexport function hostIdentity(value) { return value; }",
            "MOTH-RULE-0039",
        ),
    ] {
        for namespace in [false, true] {
            let temp = tempfile::tempdir().expect("should create temp dir");
            let dir = temp.path();
            fs::write(dir.join("@config.moth"), "[in project_name:docs]\n")
                .expect("should write config");
            let import = if namespace {
                "@drawing.js as api\n".to_owned()
            } else {
                let alias = if directive == "opaque" {
                    "Renamed"
                } else {
                    "renamed"
                };
                let selected = if directive == "param" {
                    "identity"
                } else {
                    name
                };
                format!("@drawing.js {selected} as {alias}\n")
            };
            fs::write(dir.join("@entry.moth"), &import).expect("should write page");
            let source = if directive == "param" {
                format!("/** @moth.sig identity {{{name} {declaration}")
            } else {
                format!("/** @moth.{directive} {name} {declaration}")
            };
            fs::write(dir.join("drawing.js"), &source).expect("should write js");

            let mut config = Config::new(dir.to_path_buf());
            let style_directives = StyleDirectiveRegistry::built_ins();
            let mut warning_owner = fresh_warning_owner();
            let mut frontend_surface = builder_surface_with_html_js_provider();
            let result = compile_project_frontend(
                &mut config,
                None,
                &style_directives,
                &mut frontend_surface,
                &mut warning_owner,
            );
            let reports = diagnosed_reports(&result);
            let (report, view) = reports
                .iter_severity(DiagnosticSeverity::Error)
                .find(|(_, view)| view.descriptor().code == code)
                .expect("the authored declaration must be rejected");
            let context = DiagnosticRenderContext::for_report(report);
            let primary = context
                .site_position(view.primary_site())
                .expect("the authored name has a source position");
            assert!(primary.path.ends_with("drawing.js"));
            assert_eq!(primary.start.line, 0);
            let start = u32::try_from(source.find(name).expect("name occurs in annotation"))
                .expect("fixture offset fits");
            assert_eq!(primary.start.column, start);
            assert_eq!(
                primary.end.column,
                start + u32::try_from(name.len()).expect("name fits")
            );
            let labels = view.durable_labels().collect::<Vec<_>>();
            assert_eq!(labels.len(), 1);
            assert!(matches!(
                labels[0].message,
                DurableLabelMessage::ExternalImportSite
            ));
            let import_site = context
                .site_position(labels[0].site)
                .expect("the import has an exact source position");
            assert!(import_site.path.ends_with("@entry.moth"));
            assert_eq!(import_site.start.line, 0);
            assert_eq!(import_site.start.column, 0);
            assert_eq!(import_site.end.line, 0);
            assert_eq!(import_site.end.column, "@drawing.js".len() as u32);
            let rendered = terminal::format_label_messages_view(view, context);
            assert!(
                rendered.iter().any(|line| line.contains("imported here")),
                "{rendered:?}"
            );
        }
    }
}

#[test]
fn html_js_provider_missing_export_keyword_points_into_the_js_source() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@drawing.js add\nvalue = add(1, 2)\n",
    )
    .expect("should write page");
    let js_source = "/** @moth.sig add {a I32, b I32 -> I32} */\nfunction addImpl(a, b) {\n    return a + b;\n}\n";
    fs::write(dir.join("drawing.js"), js_source).expect("should write js");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let mut frontend_surface = builder_surface_with_html_js_provider();

    let result = compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    );
    let reports = diagnosed_reports(&result);
    assert_has_diagnostic_code(&result, "MOTH-IMPORT-0022");

    let (report, view) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .find(|(_, view)| {
            view.descriptor().code == "MOTH-IMPORT-0022"
                && view.reason_key() == Some("invalid_external_module.missing_export_keyword")
        })
        .expect("missing-export diagnostic keeps its typed reason key");
    let facts = view
        .family_view::<InvalidExternalModuleView>()
        .expect("external-module reason facts remain typed");
    assert_eq!(facts.binding, Some(ExternalJsBindingShape::SigFunction));

    let context = DiagnosticRenderContext::for_report(report);
    let names = view
        .string_ids()
        .iter()
        .map(|id| context.string_table.resolve(*id))
        .collect::<Vec<_>>();
    assert_eq!(names, ["add", "addImpl"]);

    let primary = context
        .site_position(view.primary_site())
        .expect("the annotation should carry an exact JavaScript position");
    assert!(
        primary.path.ends_with("drawing.js"),
        "primary site should be the provider-owned JS source, got: {:?}",
        primary.path
    );
    assert_eq!(primary.start.line, 0);
    assert_eq!(primary.start.column, 4);

    let labels = view.durable_labels().collect::<Vec<_>>();
    assert_eq!(labels.len(), 2, "declaration and import-site labels");
    let declaration = context
        .site_position(labels[0].site)
        .expect("the declaration label should carry an exact JavaScript position");
    assert!(
        declaration.path.ends_with("drawing.js"),
        "declaration label should be in the JS source, got: {:?}",
        declaration.path
    );
    assert_eq!(declaration.start.line, 1);
    assert!(matches!(
        labels[0].message,
        DurableLabelMessage::MissingExportDeclaration
    ));
    let import_site = context
        .site_position(labels[1].site)
        .expect("the import-site label should carry the importing Moth position");
    assert!(
        import_site.path.ends_with("@entry.moth"),
        "import-site label should be the importing Moth source, got: {:?}",
        import_site.path
    );
    assert_eq!(import_site.start.line, 0);

    let rendered = terse::format_terse_diagnostic_view(view, context);
    assert!(
        rendered.contains(
            "`@moth.sig` for `add` applies to JavaScript function `addImpl`, but the function is not exported. Add `export` before `function` in `drawing.js`."
        ),
        "provider diagnostic should render the typed missing-export message, got: {rendered}"
    );
}

#[test]
fn wat_provider_checks_unused_input_bytes_before_publication() {
    use crate::compiler_frontend::compiler_messages::diagnostics::families::imports::{
        InvalidWatModuleCode, InvalidWatModuleView,
    };
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("@config.moth"),
        "[in project_name:limits]\n",
    )
    .unwrap();
    fs::write(
        root.path().join("@entry.moth"),
        "@spare.wat as spare\nvalue = 1\n",
    )
    .unwrap();
    let builder = crate::projects::html_project::html_project_builder::HtmlProjectBuilder::new();
    // A byte beyond the read cap must not be mistaken for an encoding failure or
    // silently discarded, even when the entire prefix is itself a valid module.
    let mut bytes = b"(module)".to_vec();
    bytes.resize(1024 * 1024, b' ');
    bytes.push(0xff);
    for (content, reason) in [
        (bytes.as_slice(), InvalidWatModuleCode::ResourceLimit),
        (&[0xff][..], InvalidWatModuleCode::NonUtf8Source),
    ] {
        fs::write(root.path().join("spare.wat"), content).unwrap();
        let result = compile_project_frontend(
            &mut Config::new(root.path().to_path_buf()),
            None,
            &StyleDirectiveRegistry::built_ins(),
            &mut builder.frontend_surface(),
            &mut fresh_warning_owner(),
        );
        let reports = diagnosed_reports(&result);
        let (report, view) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .find(|(_, view)| view.descriptor().code == "MOTH-IMPORT-0031")
            .expect("typed WAT source failure");
        assert_eq!(
            view.family_view::<InvalidWatModuleView>().unwrap().reason,
            reason
        );
        let site = DiagnosticRenderContext::for_report(report)
            .site_position(view.primary_site())
            .unwrap();
        assert!(site.path.ends_with("@entry.moth"));
        assert_eq!(site.start.line, 0);
    }
}

#[test]
fn wat_provider_diagnostics_retain_both_wat_sites_and_the_import_site() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("@config.moth"), "[in project_name:docs]\n").unwrap();
    fs::write(
        root.path().join("@entry.moth"),
        "@scale.wat as scale\nvalue = scale.read()\n",
    )
    .unwrap();
    fs::write(root.path().join("scale.wat"),
        "(module ;; Ω\r\n  ;; @moth.sig read {-> I32}\r\n  (func (export \"value\") (result f64) f64.const 1))\r\n").unwrap();
    let mut config = Config::new(root.path().to_path_buf());
    let builder = crate::projects::html_project::html_project_builder::HtmlProjectBuilder::new();
    let result = compile_project_frontend(
        &mut config,
        None,
        &StyleDirectiveRegistry::built_ins(),
        &mut builder.frontend_surface(),
        &mut fresh_warning_owner(),
    );
    let reports = diagnosed_reports(&result);
    let (report, view) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .find(|(_, view)| view.descriptor().code == "MOTH-IMPORT-0031")
        .expect("typed WAT rejection");
    let context = DiagnosticRenderContext::for_report(report);
    let primary = context.site_position(view.primary_site()).unwrap();
    assert!(primary.path.ends_with("scale.wat"));
    assert_eq!(primary.start.line, 1);
    let mut labels = view.durable_labels();
    let declaration = context.site_position(labels.next().unwrap().site).unwrap();
    assert!(declaration.path.ends_with("scale.wat"));
    assert_eq!(declaration.start.line, 2);
    let import = labels.next().unwrap();
    assert!(matches!(
        import.message,
        DurableLabelMessage::ExternalImportSite
    ));
    assert!(
        context
            .site_position(import.site)
            .unwrap()
            .path
            .ends_with("@entry.moth")
    );
}

#[test]
fn provider_assets_in_hir_only_handler_do_not_reach_page() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("@config.moth"),
        "[in project_name:proof]\n",
    )
    .unwrap();
    fs::write(root.path().join("@entry.moth"),
        "@reserve.wat reserve_score\n@bonus.js bonus\n@live.js display_score\nseed ~I32 = 0\n~seed = 1\nproven = seed + 2 catch {\n    then reserve_score(bonus())\n}\n$runtime\n[:[display_score(proven)]]\n").unwrap();
    fs::write(
        root.path().join("live.js"),
        "/**\n * @moth.sig display_score {score I32 -> I32}\n */\nexport function display_score(score) { return score + 10; }\n",
    ).unwrap();
    fs::write(
        root.path().join("bonus.js"),
        "import { mothOk } from \"@moth/runtime\";\n/**\n * @moth.sig bonus {-> I32}\n */\nexport function bonus() { return mothOk(9).value; }\n",
    ).unwrap();
    fs::write(
        root.path().join("reserve.wat"),
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/cases/external_wat_scalar_runtime/input/vendor/reserve.wat"
        )),
    )
    .unwrap();
    let builder = crate::projects::html_project::html_project_builder::HtmlProjectBuilder::new();
    let mut config = Config::new(root.path().to_path_buf());
    let mut warnings = fresh_warning_owner();
    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &StyleDirectiveRegistry::built_ins(),
        &mut builder.frontend_surface(),
        &mut warnings,
    ));
    let compilation =
        crate::build_system::build::ProjectCompilation::from_frontend(modules).unwrap();
    assert!(
        compilation.entries()[0]
            .external_imports
            .iter()
            .any(|import| import
                .runtime_asset
                .as_ref()
                .is_some_and(|asset| asset.wasm.is_some())),
        "this regression needs a provider remaining in the HIR union before JS numeric proofs"
    );
    assert!(
        compilation.entries()[0]
            .external_imports
            .iter()
            .any(|import| {
                import
                    .required_runtime_imports
                    .iter()
                    .any(|dependency| dependency.module_name == "@moth/runtime")
            }),
        "the ordinary JS helper edge must still be present before lowering"
    );
    let project = build_html_backend(
        &builder,
        compilation,
        &config,
        crate::build_system::BuildProfile::Dev,
        &mut warnings,
    )
    .unwrap();
    let [asset] = project.deferred_resources.as_slice() else {
        panic!("only the live JS provider should be copied");
    };
    assert!(asset.relative_output_path.ends_with("live.js"));
    use crate::build_system::build::FileKind;
    for file in &project.output_files {
        match file.file_kind() {
            FileKind::Wasm(_) => panic!(
                "discarded handler emitted {:?}",
                file.relative_output_path()
            ),
            FileKind::Js(js) => {
                assert!(crate::projects::html_project::external_js::runtime_glue::is_glue_module_output_path(file.relative_output_path()));
                assert!(!js.contains("bonus.js"));
            }
            FileKind::Html(html) => assert!(!html.contains("@moth/runtime")),
            _ => {}
        }
    }
    assert_html_output(root.path(), "13");
}

#[test]
fn wat_provider_rebuild_owns_the_prepared_bytes_and_rejects_a_removed_export() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let root = tempfile::tempdir().unwrap();
    let dependency = root.path().join("scale.wat");
    fs::write(root.path().join("@config.moth"), "[in project_name:docs]\n").unwrap();
    fs::write(
        root.path().join("@entry.moth"),
        "@scale.wat as scale\n$runtime\n[:[scale.read()]]\n",
    )
    .unwrap();
    let source =
        "(module\n;; @moth.sig read {-> I32}\n(func (export \"read\") (result i32) i32.const 42))";
    let builder = crate::projects::html_project::html_project_builder::HtmlProjectBuilder::new();
    let compile = |config: &mut Config, warnings: &mut BoundaryAccumulator| {
        compile_project_frontend(
            config,
            None,
            &StyleDirectiveRegistry::built_ins(),
            &mut builder.frontend_surface(),
            warnings,
        )
    };
    let build = |source: &str| {
        fs::write(&dependency, source).unwrap();
        let mut config = Config::new(root.path().to_path_buf());
        let mut warnings = fresh_warning_owner();
        let modules = successful_compilation_value(compile(&mut config, &mut warnings));
        let compilation =
            crate::build_system::build::ProjectCompilation::from_frontend(modules).unwrap();
        fs::remove_file(&dependency).unwrap();
        let project = build_html_backend(
            &builder,
            compilation,
            &config,
            crate::build_system::BuildProfile::Dev,
            &mut warnings,
        )
        .unwrap();
        let glue = project.output_files.iter().find(|output| {
            crate::projects::html_project::external_js::runtime_glue::is_glue_module_output_path(output.relative_output_path())
        }).expect("selected provider needs glue").relative_output_path().to_owned();
        let mut wasm = project.output_files.into_iter().filter(|output| {
            output.relative_output_path() == std::path::Path::new("_moth/wasm/scale.wasm")
        });
        let output = wasm.next().unwrap();
        assert!(wasm.next().is_none());
        let crate::build_system::build::FileKind::Wasm(bytes) = output.file_kind() else {
            panic!("assembled Wasm expected")
        };
        (crate::build_system::utils::stable_content_hash(bytes), glue)
    };
    let (original_bytes, original_glue) = build(source);
    let (updated_bytes, updated_glue) = build(&source.replace("42", "43"));
    assert_ne!(original_bytes, updated_bytes);
    assert_ne!(original_glue, updated_glue);
    let (same_bytes, new_site_glue) = build(&source.replace(";; @moth.sig", ";;   @moth.sig"));
    assert_eq!(original_bytes, same_bytes);
    assert_ne!(
        original_glue, new_site_glue,
        "a relocated annotation must refresh the glue's source attribution"
    );
    fs::write(dependency, source.replace("(export \"read\")", "")).unwrap();
    let result = compile(
        &mut Config::new(root.path().to_path_buf()),
        &mut fresh_warning_owner(),
    );
    assert_has_diagnostic_code(&result, "MOTH-IMPORT-0031");
}

#[test]
fn html_js_provider_repeated_imports_reuse_cache() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@drawing.js draw\n@other run\nvalue = draw()\nother_value = run()\n",
    )
    .expect("should write entry");
    fs::write(
        dir.join("other.moth"),
        "@drawing.js draw as render_again\nrun {  -> I32:\n    return render_again()\n}\n",
    )
    .expect("should write helper source");
    fs::write(
        dir.join("drawing.js"),
        "/**\n * @moth.sig draw {-> I32}\n */\nexport function draw() { return 1; }\n",
    )
    .expect("should write js");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let mut frontend_surface = builder_surface_with_html_js_provider();

    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    let module = modules
        .successful_module_views()
        .next()
        .expect("expected one module");

    assert_eq!(
        module.link_facts.external_import_candidates.len(),
        1,
        "same JS file imported twice should produce one deduped module external import"
    );
}

#[test]
fn html_js_provider_fallible_function_with_error_return_compiles() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        "@drawing.js Canvas, get_canvas\nrun {  -> Canvas, Error!:\n    return get_canvas(\"game\")!\n}\n",
    )
    .expect("should write page");
    fs::write(
        dir.join("drawing.js"),
        "import { mothOk } from \"@moth/runtime\";\n/**\n * @moth.opaque Canvas\n */\n/**\n * @moth.sig get_canvas {id [Char] -> Canvas, Error!}\n */\nexport function getCanvas(id) {\n    return mothOk({});\n}\n",
    )
    .expect("should write js");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = fresh_warning_owner();
    let mut frontend_surface = builder_surface_with_html_js_provider();

    let modules = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));

    assert!(
        modules
            .successful_module_views()
            .any(|module| module_contains_external_module_export(module, "getCanvas")),
        "HIR should contain JS export metadata for fallible JS function"
    );

    fs::write(
        dir.join("@entry.moth"),
        "@drawing.js Canvas, get_canvas\nrun {  -> Canvas, Error!:\n    return get_canvas(true)!\n}\n",
    )
    .expect("should write page with mismatched argument");
    let result = compile_project_frontend(
        &mut Config::new(dir),
        None,
        &style_directives,
        &mut builder_surface_with_html_js_provider(),
        &mut fresh_warning_owner(),
    );
    let (report, view) = diagnosed_reports(&result)
        .iter_severity(DiagnosticSeverity::Error)
        .find(|(_, view)| view.descriptor().code == "MOTH-TYPE-0001")
        .expect("the JS text parameter rejects a Bool argument");
    let rendered =
        terse::format_terse_diagnostic_view(view, DiagnosticRenderContext::for_report(report));
    assert!(
        rendered.contains("expected String, found Bool"),
        "the mismatch should display the canonical String type, got: {rendered}"
    );
}
