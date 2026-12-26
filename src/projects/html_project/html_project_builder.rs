//! HTML project builder orchestration.
//!
//! WHAT: coordinates module output-path resolution, entry route selection, and backend selection.
//! WHY: project builders own artifact assembly policy while compiler backends stay generic.
use crate::backends::backend_feature_validation::{
    BackendFeatureValidationInput, validate_hir_backend_feature_support,
    validate_hir_linked_function_targets,
};
use crate::backends::external_package_validation::{
    BackendTarget, validate_hir_external_package_support,
};
use crate::build_system::BuildProfile;
use crate::build_system::backend_build_context::BackendBuildContext;
use crate::build_system::build::{
    BackendBuilder, BackendInvocationFailure, DeferredResourceOutput, FileKind, OutputFile,
    Project, ProjectCompilation, ProjectEntry, SiteCheck,
};
use crate::build_system::create_project_modules::resource_inputs::ResourceInputRegistry;
use crate::build_system::output::{BuilderIdentity, CleanupPolicy, output_root_settings};
use crate::builder_surface::config_schema::{ConfigSchemaField, NamedConfigSectionSchema};
use crate::builder_surface::{BuilderSurface, OptionalSourceKind, PackageOrigin};
use crate::compiler_frontend::Flag;
use crate::compiler_frontend::builder_root_slots::{
    PackageTypeExport, RootSlotContract, RootSlotSupply, RootSlotType,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::{DiagnosticDraft, PreparedFailure};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::paths::resource_identity::StableResourceOwnerId;
use crate::compiler_frontend::source::FrozenIdentityHandle;
use crate::compiler_frontend::symbols::path_interner::PathTable;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use crate::projects::html_project::binding_packages::web::register_web_binding_packages;
use crate::projects::html_project::compile_input::{
    HtmlModuleCompileContext, HtmlModuleCompileInput,
};
use crate::projects::html_project::diagnostics::{
    capture_html_diagnostic, no_entry_root_diagnostic,
};
use crate::projects::html_project::document_config::parse_html_document_config;
use crate::projects::html_project::external_js::js_import_provider::JsExternalImportProvider;
use crate::projects::html_project::external_js::runtime_assets::register_js_runtime_asset_sources;
use crate::projects::html_project::external_js::runtime_emission_plan::HtmlExternalRuntimeEmissionPlan;
use crate::projects::html_project::external_js::runtime_glue::{
    emit_build_runtime_modules, is_glue_module_output_path, planned_runtime_module_output_paths,
};
use crate::projects::html_project::html_slot_plan::ROUTES_ROOT_SLOT;
use crate::projects::html_project::js_path::{HtmlJsCompileInput, compile_html_module_js};
use crate::projects::html_project::resource_output_plan::{
    HtmlResourceOutputPlan, OutputProducer, ResourceDiagnosticSite,
};
use crate::projects::html_project::site_plan::{HtmlSitePlan, plan_html_site};
use crate::projects::html_project::structural_url_renderer::StructuralUrlRenderer;
use crate::projects::html_project::wasm::artifacts::compile_html_module_wasm;
use crate::projects::routing::parse_html_site_config;
use crate::projects::settings::{Config, ProjectConfigError};
use std::collections::HashMap;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn capture_module_diagnostic(
    mut diagnostic: DiagnosticDraft,
    generated_source_owner: Option<&FrozenIdentityHandle>,
    type_environment: &TypeEnvironment,
    path_table: &Arc<PathTable>,
    root_string_table: &StringTable,
) -> PreparedFailure {
    if let Some(donor) = generated_source_owner {
        diagnostic.attach_frozen_identity_handle_if_missing(donor.clone());
    }
    capture_html_diagnostic(
        diagnostic,
        root_string_table,
        Some(type_environment),
        || Some(Arc::clone(path_table)),
    )
}

const WEB_SITE_SOURCE_PACKAGE_PREFIX: &str = "builder/web/site";

#[derive(Debug, Default)]
pub struct HtmlProjectBuilder {
    include_test_packages: bool,
}

impl HtmlProjectBuilder {
    /// Constructs the production HTML project builder.
    ///
    /// WHAT: builds ordinary HTML projects without the integration-test packages.
    pub fn new() -> Self {
        Self {
            include_test_packages: false,
        }
    }

    /// Constructs an HTML builder for an integration case.
    ///
    /// WHAT: enables the integration-test packages for the case build.
    pub(crate) fn for_integration_tests() -> Self {
        Self {
            include_test_packages: true,
        }
    }
}

impl BackendBuilder for HtmlProjectBuilder {
    type Error = Infallible;

    fn builder_identity(&self) -> BuilderIdentity {
        BuilderIdentity::html()
    }

    fn build_backend(
        &self,
        mut project_compilation: ProjectCompilation,
        config: &Config,
        build_profile: BuildProfile,
        flags: &[Flag],
        backend_context: &mut BackendBuildContext,
    ) -> Result<Project, BackendInvocationFailure<Self::Error>> {
        if project_compilation.entry_count() == 0 {
            // HTML build/dev produce executable pages. The shared frontend compiles facade-only
            // projects for package-capable builders, so this builder enforces its own entry
            // requirement after compilation and reports the shared no-entry diagnostic against
            // the source root the frontend compiled. An empty project tree also has no entries,
            // so it reports the same user diagnostic rather than an internal failure.
            let mut diagnostic_strings = backend_context.diagnostic_strings();
            let diagnostic = no_entry_root_diagnostic(
                project_compilation.source_root(),
                &mut diagnostic_strings,
            );
            return Err(capture_html_diagnostic(
                diagnostic,
                diagnostic_strings.strings(),
                None,
                || None,
            )
            .into());
        }

        let wasm_enabled = flags.contains(&Flag::HtmlWasm);
        let mut resource_inputs = project_compilation.take_resource_inputs();
        let entries = project_compilation.entries();
        let HtmlSitePlan {
            site_config,
            document_config,
            entry_paths,
            pages,
            generated,
            outputs: mut output_plan,
        } = plan_html_site(
            &entries,
            config,
            wasm_enabled,
            &mut backend_context.diagnostic_strings(),
        )?;
        // Build the owned runtime plan before consuming the entry views. It owns its asset and
        // specifier facts, so the loop can move each entry instead of cloning the view.
        let runtime_emission_plan = HtmlExternalRuntimeEmissionPlan::from_import_sets(
            entries.iter().map(|entry| entry.external_imports),
        );
        claim_runtime_outputs(
            &runtime_emission_plan,
            &mut output_plan,
            &mut backend_context.diagnostic_strings(),
        )?;

        let mut output_files = Vec::new();
        // Each glue path maps to its first owning entry and its index in `output_files`.
        let mut glue_outputs: HashMap<PathBuf, (&Path, usize)> = HashMap::new();
        let mut entry_pages = Vec::with_capacity(pages.len());
        let mut homepage = None;
        for (entry, page) in entries.into_iter().zip(&pages) {
            let entry_point = entry
                .module
                .metadata
                .require_entry("HTML entry artefact planning")?
                .entry_point
                .as_path();
            let compiled_outputs = self.compile_one_module(
                HtmlModuleCompileContext {
                    entry,
                    slot_plan: &page.slot_plan,
                    route: &page.route,
                    structural_url_renderer: &StructuralUrlRenderer::new(
                        &output_plan,
                        &page.base,
                        &site_config.origin,
                    ),
                    project_name: config.project_name.as_str(),
                    document_config: &document_config,
                    build_profile,
                    wasm_enabled,
                },
                backend_context,
            )?;
            for output_file in compiled_outputs {
                // Lowering decides glue names from glue source. Every other output was claimed by
                // the site plan.
                let output_path = output_file.relative_output_path();
                if is_glue_module_output_path(output_path) {
                    if let Some(&(existing_entry_point, existing_index)) =
                        glue_outputs.get(output_path)
                    {
                        require_shared_glue_source(
                            &output_files[existing_index],
                            existing_entry_point,
                            &output_file,
                            entry_point,
                        )?;
                        continue;
                    }
                    output_plan.claim_output(
                        output_path,
                        OutputProducer::Companion("JavaScript"),
                        None,
                        &mut backend_context.diagnostic_strings(),
                    )?;
                    glue_outputs
                        .insert(output_path.to_path_buf(), (entry_point, output_files.len()));
                }
                output_files.push(output_file);
            }

            if entry_paths.is_homepage_entry(entry_point) {
                homepage = Some(page.html_path.clone());
            } else {
                entry_pages.push(page.html_path.clone());
            }
        }
        // Directory dev launch uses the real homepage when one exists, otherwise the
        // lexicographically first existing route. It must never invent a homepage output.
        if entry_paths.is_directory_build() {
            entry_pages.sort_unstable();
        }
        entry_pages.splice(..0, homepage);

        for output in &generated {
            output_files.push(output.render(
                &output_plan,
                &site_config,
                &document_config,
                config.project_name.as_str(),
            )?);
        }

        // Provider JS assets become deferred resource outputs, so their canonical byte sources
        // attach to the shared registry.
        register_js_runtime_asset_sources(&runtime_emission_plan, &mut resource_inputs)?;
        output_files.extend(emit_build_runtime_modules(&runtime_emission_plan)?);
        let deferred_resources = attach_planned_resource_sources(output_plan, &resource_inputs)?;

        Ok(Project {
            output_files,
            entry_pages,
            cleanup_policy: CleanupPolicy::html(),
            deferred_resources,
            resource_inputs,
        })
    }

    fn site_check(&self) -> Option<SiteCheck> {
        Some(check_html_site)
    }

    fn validate_project_config(
        &self,
        config: &Config,
        diagnostic_strings: &mut DiagnosticStringBuilder,
    ) -> Result<(), ProjectConfigError> {
        // Validate HTML-specific configuration up front so build/dev runtime behavior stays
        // deterministic and all routing-policy mistakes are surfaced as config errors.
        parse_html_site_config(config, diagnostic_strings)?;
        parse_html_document_config(config, diagnostic_strings)?;

        Ok(())
    }

    fn frontend_surface(&self) -> BuilderSurface {
        let mut builder_surface = BuilderSurface::with_mandatory_core();
        // `@builder/web/site` is not part of the standard template prelude, so consumers need an
        // explicit dependency clause to use it.
        builder_surface
            .source_packages
            .register_compiler_shipped_filesystem_root(
                WEB_SITE_SOURCE_PACKAGE_PREFIX,
                BuilderSurface::builtin_source_package_root(WEB_SITE_SOURCE_PACKAGE_PREFIX),
                PackageOrigin::Builder,
            )
            .expect("the built-in @builder/web/site source package registers once");

        crate::builder_surface::core_packages::register_optional_core_packages(
            &mut builder_surface.binding_packages,
        );

        let web_package_metadata =
            register_web_binding_packages(&mut builder_surface.binding_packages);
        builder_surface
            .builder_runtime_packages
            .extend(web_package_metadata);

        Self::register_html_config_keys(&mut builder_surface);

        // HTML metadata and document slots are builder-owned names. The compiler validates the
        // destination set without knowing which names this builder registers.
        for root_slot in [
            "title",
            "description",
            "lang",
            "favicon",
            "body_style",
            "stylesheets",
            "head",
        ] {
            builder_surface.register_root_slot(root_slot, RootSlotContract::collected_text());
        }
        builder_surface.register_root_slot(
            ROUTES_ROOT_SLOT,
            RootSlotContract {
                received: RootSlotType::Collection(Box::new(RootSlotType::Exported(
                    PackageTypeExport::new(
                        PackageOrigin::Builder,
                        WEB_SITE_SOURCE_PACKAGE_PREFIX,
                        "",
                        "Route",
                    ),
                ))),
                supply: RootSlotSupply::Collect,
                required: false,
            },
        );

        // `.mtf` is compiler-supported under every builder. The HTML builder only selects the
        // optional plain Markdown kind.
        builder_surface
            .source_file_kinds
            .register(OptionalSourceKind::PlainMarkdown);

        builder_surface
            .external_import_providers
            .register(std::sync::Arc::new(JsExternalImportProvider::new()));

        if self.include_test_packages {
            builder_surface.binding_packages = builder_surface
                .binding_packages
                .with_test_packages_for_integration();
        }

        builder_surface
            .validate()
            .expect("the HTML builder surface is valid");
        builder_surface
    }
}

impl HtmlProjectBuilder {
    /// Every HTML setting is optional. The routing and document parsers own their defaults and
    /// domain checks.
    fn register_html_config_keys(builder_surface: &mut BuilderSurface) {
        let fields = [
            ("origin", RootSlotType::Text),
            ("page_url_style", RootSlotType::Text),
            ("redirect_index_html", RootSlotType::Bool),
            ("html_lang", RootSlotType::Text),
            ("html_title_prefix", RootSlotType::Text),
            ("html_title_postfix", RootSlotType::Text),
            (
                "html_favicon",
                RootSlotType::Optional(Box::new(RootSlotType::Text)),
            ),
            ("html_inject_charset", RootSlotType::Bool),
            ("html_inject_viewport", RootSlotType::Bool),
            ("html_inject_color_scheme", RootSlotType::Bool),
            ("html_inject_core_css", RootSlotType::Bool),
            ("html_body_style", RootSlotType::Text),
        ]
        .map(|(name, shape)| ConfigSchemaField::new(name, shape))
        .into_iter()
        .chain(output_root_settings())
        .collect();

        builder_surface
            .config_schemas
            .register_project_section(NamedConfigSectionSchema {
                name: "html".into(),
                fields,
            });
    }

    /// Compile one module through the appropriate builder path (JS-only or HTML+Wasm).
    fn compile_one_module(
        &self,
        context: HtmlModuleCompileContext<'_>,
        backend_context: &mut BackendBuildContext,
    ) -> Result<Vec<OutputFile>, PreparedFailure> {
        let HtmlModuleCompileContext {
            entry:
                ProjectEntry {
                    module,
                    reachability,
                    external_imports,
                    linked_modules,
                    source_function_names,
                    module_private_function_names,
                    generated_function_names,
                    all_generated_function_names,
                    ..
                },
            slot_plan,
            route,
            structural_url_renderer,
            project_name,
            document_config,
            build_profile,
            wasm_enabled,
        } = context;

        let entry_metadata = module
            .metadata
            .require_entry("HTML module artefact compilation")?;

        // Validate that every selected external call has lowering metadata for the target.
        // WHY: fail early with a structured Rule error at the call site rather than a vague
        // backend-internal error during lowering.
        let backend_target = if wasm_enabled {
            BackendTarget::Wasm
        } else {
            BackendTarget::Js
        };
        {
            let mut diagnostic_strings = backend_context.diagnostic_strings();
            validate_hir_external_package_support(
                reachability,
                module.link_facts.external_package_registry.as_ref(),
                backend_target,
                &mut diagnostic_strings,
            )
            .map_err(|diagnostic| {
                capture_module_diagnostic(
                    diagnostic,
                    None,
                    &module.executable.type_environment,
                    &module.executable.path_table,
                    diagnostic_strings.strings(),
                )
            })?;
        }

        {
            let mut diagnostic_strings = backend_context.diagnostic_strings();
            validate_hir_backend_feature_support(
                BackendFeatureValidationInput {
                    hir: &module.executable.hir,
                    reachability,
                    target: backend_target,
                    type_environment: Some(&module.executable.type_environment),
                },
                &mut diagnostic_strings,
            )
            .map_err(|diagnostic| {
                capture_module_diagnostic(
                    diagnostic,
                    None,
                    &module.executable.type_environment,
                    &module.executable.path_table,
                    diagnostic_strings.strings(),
                )
            })?;
        }

        for linked in &linked_modules {
            {
                let mut diagnostic_strings = backend_context.diagnostic_strings();
                validate_hir_external_package_support(
                    linked.reachability,
                    linked.module.link_facts.external_package_registry.as_ref(),
                    backend_target,
                    &mut diagnostic_strings,
                )
                .map_err(|diagnostic| {
                    capture_module_diagnostic(
                        diagnostic,
                        linked.generated_source_owner,
                        &linked.module.executable.type_environment,
                        &linked.module.executable.path_table,
                        diagnostic_strings.strings(),
                    )
                })?;
            }

            {
                let mut diagnostic_strings = backend_context.diagnostic_strings();
                validate_hir_backend_feature_support(
                    BackendFeatureValidationInput {
                        hir: &linked.module.executable.hir,
                        reachability: linked.reachability,
                        target: backend_target,
                        type_environment: Some(&linked.module.executable.type_environment),
                    },
                    &mut diagnostic_strings,
                )
                .map_err(|diagnostic| {
                    capture_module_diagnostic(
                        diagnostic,
                        linked.generated_source_owner,
                        &linked.module.executable.type_environment,
                        &linked.module.executable.path_table,
                        diagnostic_strings.strings(),
                    )
                })?;
            }
        }

        // Call-target gate: runs after every linked module passed its own shape validation, so a
        // callee's specific diagnostic keeps precedence over this call-site rejection.
        {
            let mut diagnostic_strings = backend_context.diagnostic_strings();
            validate_hir_linked_function_targets(
                BackendFeatureValidationInput {
                    hir: &module.executable.hir,
                    reachability,
                    target: backend_target,
                    type_environment: Some(&module.executable.type_environment),
                },
                &mut diagnostic_strings,
            )
            .map_err(|diagnostic| {
                capture_module_diagnostic(
                    diagnostic,
                    None,
                    &module.executable.type_environment,
                    &module.executable.path_table,
                    diagnostic_strings.strings(),
                )
            })?;
        }

        let compile_input = HtmlModuleCompileInput {
            hir_module: &module.executable.hir,
            path_table: &module.executable.path_table,
            resource_table: &module.executable.resource_table,
            reachability,
            type_environment: &module.executable.type_environment,
            const_fragments: &entry_metadata.const_top_level_fragments,
            slot_plan,
            borrow_facts: module.executable.borrow_analysis.borrow_facts(),
            numeric_proofs: &module.executable.numeric_proofs,
            project_name,
            document_config,
            build_profile,
            root_activity: &entry_metadata.root_activity,
            external_package_registry: Arc::clone(&module.link_facts.external_package_registry),
        };
        if wasm_enabled {
            let compiled_wasm = compile_html_module_wasm(
                &compile_input,
                backend_context.strings(),
                route,
                structural_url_renderer,
            )?;
            Ok(compiled_wasm)
        } else {
            let compiled_js = compile_html_module_js(
                HtmlJsCompileInput {
                    module,
                    external_imports,
                    linked_modules: &linked_modules,
                    source_function_names,
                    module_private_function_names,
                    generated_function_names,
                    all_generated_function_names,
                    structural_url_renderer,
                    compile_input: &compile_input,
                    route,
                },
                backend_context.strings(),
            )?;
            Ok(compiled_js)
        }
    }
}

/// Check the outputs which every build of these entries shares.
fn check_html_site(
    compilation: &ProjectCompilation,
    config: &Config,
    strings: &mut DiagnosticStringBuilder,
) -> Result<(), PreparedFailure> {
    plan_html_site(&compilation.entries(), config, false, strings).map(|_| ())
}

/// Claim the provider assets and runtime modules which the selected entries import.
fn claim_runtime_outputs(
    runtime_emission_plan: &HtmlExternalRuntimeEmissionPlan,
    output_plan: &mut HtmlResourceOutputPlan,
    strings: &mut DiagnosticStringBuilder,
) -> Result<(), PreparedFailure> {
    // A provider declares where its asset goes, so a collision with a page resource names both
    // semantic origins.
    for asset in runtime_emission_plan.js_assets().values() {
        output_plan.plan_provider_runtime_asset(
            asset.origin.clone(),
            asset.source_span.map(ResourceDiagnosticSite::project),
            strings,
        )?;
    }
    for output_path in
        planned_runtime_module_output_paths(runtime_emission_plan.runtime_module_specifiers())
    {
        output_plan.claim_output(
            &output_path,
            OutputProducer::Companion("JavaScript"),
            None,
            strings,
        )?;
    }
    Ok(())
}

/// Resolve the byte-free resource plan into deferred outputs.
///
/// Every planned origin must carry an explicit Stage 0 or provider source attachment before the
/// writer may materialise it, so a planned output with no registered source is an internal
/// invariant violation rather than a guessable filesystem source.
fn attach_planned_resource_sources(
    output_plan: HtmlResourceOutputPlan,
    resource_inputs: &ResourceInputRegistry,
) -> Result<Vec<DeferredResourceOutput>, InfrastructureFailure> {
    output_plan
        .into_records()
        .into_iter()
        .map(|record| {
            let source_id = resource_inputs
                .source_for_origin(&record.origin)
                .ok_or_else(|| {
                    let owner_kind =
                        if matches!(record.origin.owner(), StableResourceOwnerId::Provider(_)) {
                            "provider-owned"
                        } else {
                            "module-owned"
                        };
                    InfrastructureFailure::internal(
                        CompilerStage::ProjectBuildAssembly,
                        format!(
                            "planned {owner_kind} resource origin {:?} has no registered source attachment",
                            record.origin
                        ),
                    )
                })?;
            Ok(DeferredResourceOutput {
                relative_output_path: record.output_path,
                source_id,
            })
        })
        .collect()
}

/// Require a repeated glue path to repeat the glue the build already holds.
///
/// WHY: glue files are named by a digest of their source, so pages selecting the same wrappers
///      claim one path and share one file. Different bytes under that path mean the digest
///      collided, and picking either file would break the other page's imports.
fn require_shared_glue_source(
    existing: &OutputFile,
    existing_entry_point: &Path,
    repeated: &OutputFile,
    repeated_entry_point: &Path,
) -> Result<(), InfrastructureFailure> {
    match (existing.file_kind(), repeated.file_kind()) {
        (FileKind::Js(existing_source), FileKind::Js(repeated_source))
            if existing_source == repeated_source =>
        {
            Ok(())
        }
        _ => Err(InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            format!(
                "Generated JS glue path '{}' has different contents for entries '{}' and '{}'.",
                portable_path_text(repeated.relative_output_path()),
                portable_path_text(existing_entry_point),
                portable_path_text(repeated_entry_point),
            ),
        )),
    }
}

#[cfg(test)]
#[path = "tests/html_project_builder_tests.rs"]
mod tests;
