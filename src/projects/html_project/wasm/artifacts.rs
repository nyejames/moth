//! HTML+Wasm artifact planning and emission helpers.
//!
//! WHAT: coordinates HTML-builder-specific planning around the generic Wasm backend.
//! WHY: this keeps orchestration concerns local to the builder and avoids leaking HTML policy
//! into backend lowering/emission modules.

use crate::backends::js::{JsLoweringConfig, lower_hir_to_js};
use crate::backends::wasm::backend::lower_hir_to_wasm_module;
use crate::backends::wasm::request::WasmBackendRequest;
use crate::build_system::build::{FileKind, OutputFile};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::projects::html_project::compile_input::HtmlModuleCompileInput;
use crate::projects::html_project::document_config::HtmlDocumentConfig;
use crate::projects::html_project::document_shell::{
    HtmlDocumentShellInput, render_html_document_shell,
};
use crate::projects::html_project::html_slot_plan::HtmlSlotPlan;
use crate::projects::html_project::js_path::render_entry_fragments;
use crate::projects::html_project::output_plan::{CanonicalPageRoute, plan_wasm_output_from_route};
use crate::projects::html_project::structural_url_renderer::StructuralUrlRenderer;
use crate::projects::html_project::wasm::export_plan::{
    HtmlWasmExportPlan, build_html_wasm_export_plan,
};
use crate::projects::html_project::wasm::js_bootstrap::generate_wasm_bootstrap_js;
use crate::projects::html_project::wasm::request::build_wasm_backend_request;
use crate::timing_scope;
use std::fmt::Write as _;
use std::sync::Arc;

const SHOW_HTML_WASM_PLAN: bool = false;
const SHOW_HTML_WASM_EXPORTS: bool = false;

#[derive(Debug, Clone)]
pub(crate) struct HtmlWasmBuildPlan {
    /// Deterministic export selection and wrapper naming policy for this module.
    pub export_plan: HtmlWasmExportPlan,
    /// Ordered runtime slot IDs derived from the compiler-owned entry PushRuntimeFragment sequence.
    pub js_entry_slot_ids: Vec<String>,
    /// JS start invocation snippet reused in bootstrap emission and debug summaries.
    pub js_start_invocation: String,
    /// Generic backend request derived from builder policy.
    pub wasm_request: WasmBackendRequest,
}

#[derive(Debug, Clone)]
pub(crate) struct HtmlWasmArtifacts {
    /// Final emitted wasm binary for this route module.
    pub wasm_bytes: Vec<u8>,
    /// Generated page bootstrap JavaScript loaded by `index.html`.
    pub bootstrap_js: String,
    /// Route document shell with runtime slot mounts and script include.
    pub html: String,
}

/// Inputs required to emit final route artifacts for HTML+Wasm mode.
///
/// WHAT: groups backend outputs plus route/document metadata used during final emission.
/// WHY: emission is called from one orchestration site and should avoid a long argument list.
pub(crate) struct HtmlWasmArtifactEmitInput<'a> {
    pub entry_fragment_html: &'a str,
    pub route: &'a CanonicalPageRoute,
    pub project_name: &'a str,
    pub document_config: &'a HtmlDocumentConfig,
    pub slot_plan: &'a HtmlSlotPlan,
    pub js_bundle: &'a str,
    /// URLs of both companions as the page's browser resolves them.
    pub js_url: &'a str,
    pub wasm_url: &'a str,
    pub wasm_bytes: Vec<u8>,
}
#[derive(Debug, Clone, Default)]
pub(crate) struct HtmlWasmDebugOutputs {
    /// Builder-local export/runtime planning summary.
    pub plan_summary: Option<String>,
    /// Helper export requirements summary for deterministic debugging.
    pub helper_exports_summary: Option<String>,
    /// Artifact paths/sizes summary for golden-style assertions.
    pub artifact_summary: Option<String>,
}

/// Compiles a single module through the HTML+Wasm builder path.
///
/// WHAT: lowers JS and Wasm artifacts, generates bootstrap JS, and emits route-indexed outputs.
/// WHY: keeps the HTML builder in charge of artifact layout while delegating Wasm lowering.
pub(crate) fn compile_html_module_wasm(
    input: &HtmlModuleCompileInput<'_>,
    string_table: &StringTable,
    route: &CanonicalPageRoute,
    structural_url_renderer: &StructuralUrlRenderer<'_>,
) -> Result<Vec<OutputFile>, InfrastructureFailure> {
    // Record the full Wasm build duration on every exit path (success or error).
    timing_scope!(
        timing_guard_backend_wasm_total,
        crate::timing::TimingMetric::BackendWasmTotal
    );

    // Place per-route artifacts from the already-derived route projections. This lane never
    // parses a logical path to recover route semantics.
    let output_plan = plan_wasm_output_from_route(route);
    let executable = &input.module.executable;
    let registry = &input.module.link_facts.external_package_registry;
    let borrow_facts = executable.borrow_analysis.borrow_facts();
    let structural_string_urls = structural_url_renderer.lowering_map(
        &executable.resource_table,
        input.reachability,
        string_table,
    )?;
    let js_lowering_config = JsLoweringConfig::html_wasm_companion(
        input.build_profile.is_release(),
        Arc::clone(registry),
        input.reachability.backend_selection().clone(),
    )
    .with_structural_string_urls(Arc::clone(&structural_string_urls))
    .with_borrow_facts(borrow_facts);
    let js_module = lower_hir_to_js(
        &executable.hir,
        &executable.numeric_proofs,
        string_table,
        js_lowering_config,
        &executable.type_environment,
        &executable.path_table,
    )?;

    let (entry_fragment_html, slot_ids) = render_entry_fragments(
        input.const_fragments,
        input.root_activity.runtime_fragment_count,
        structural_url_renderer,
    )?;
    let mut build_plan = build_html_wasm_plan(&executable.hir, input.reachability, slot_ids)?;
    build_plan.wasm_request.external_package_registry = Arc::clone(registry);
    build_plan.wasm_request.structural_string_urls = Some(structural_string_urls);

    let wasm_result = {
        timing_scope!(
            timing_guard_backend_wasm_lower_wasm,
            crate::timing::TimingMetric::BackendWasmLower
        );
        lower_hir_to_wasm_module(
            &executable.hir,
            borrow_facts,
            &executable.numeric_proofs,
            &build_plan.wasm_request,
            string_table,
            &executable.type_environment,
            &executable.path_table,
        )?
    };
    let wasm_bytes = wasm_result.wasm_bytes.unwrap_or_else(|| {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "HTML Wasm mode expected emitted wasm bytes, but the backend returned none"
        )
    });

    let js_path = output_plan.js_path.expect("Wasm plan always has a js_path");
    let wasm_path = output_plan
        .wasm_path
        .expect("Wasm plan always has a wasm_path");
    let base = structural_url_renderer.base();
    let artifacts = {
        timing_scope!(
            timing_guard_backend_wasm_artifact_assembly,
            crate::timing::TimingMetric::BackendWasmArtifacts
        );
        emit_html_wasm_artifacts(
            &build_plan,
            HtmlWasmArtifactEmitInput {
                entry_fragment_html: &entry_fragment_html,
                route,
                project_name: input.project_name,
                document_config: input.document_config,
                slot_plan: input.slot_plan,
                js_bundle: &js_module.source,
                js_url: &base.url_to(&js_path)?,
                wasm_url: &base.url_to(&wasm_path)?,
                wasm_bytes,
            },
        )?
    };
    if SHOW_HTML_WASM_PLAN || SHOW_HTML_WASM_EXPORTS {
        let debug_outputs = build_debug_outputs(&build_plan, &artifacts);
        emit_debug_outputs_if_enabled(&debug_outputs);
    }

    Ok(vec![
        OutputFile::new(output_plan.html_path, FileKind::Html(artifacts.html)),
        OutputFile::new(js_path, FileKind::Js(artifacts.bootstrap_js)),
        OutputFile::new(wasm_path, FileKind::Wasm(artifacts.wasm_bytes)),
    ])
}

/// Builds builder-local Wasm planning state before invoking the backend.
///
/// WHAT: keeps request construction deterministic and debuggable.
/// WHY: HTML orchestration must remain explicit and stable while backend internals evolve.
pub(crate) fn build_html_wasm_plan(
    hir_module: &HirModule,
    reachability: &crate::compiler_frontend::hir::reachability::HirReachability,
    js_entry_slot_ids: Vec<String>,
) -> Result<HtmlWasmBuildPlan, InfrastructureFailure> {
    let export_plan = build_html_wasm_export_plan(hir_module)?;
    let wasm_request = build_wasm_backend_request(&export_plan, reachability);
    // WHY: the compiler-owned entry is exported as "moth_start"; JS evaluates it directly and consumes the
    //      returned fragment Vec handle. No JS-side wrapper installation is part of the contract.
    let js_start_invocation = String::from("instance.exports.moth_start()");

    Ok(HtmlWasmBuildPlan {
        export_plan,
        js_entry_slot_ids,
        js_start_invocation,
        wasm_request,
    })
}

/// Emits final HTML+Wasm artifacts from the builder plan and backend output.
///
/// WHAT: produces `page.js`, `page.wasm`, and route `index.html`.
/// WHY: keeping one emission function avoids path/policy drift across call sites.
pub(crate) fn emit_html_wasm_artifacts(
    plan: &HtmlWasmBuildPlan,
    input: HtmlWasmArtifactEmitInput<'_>,
) -> Result<HtmlWasmArtifacts, InfrastructureFailure> {
    let HtmlWasmArtifactEmitInput {
        entry_fragment_html,
        route,
        project_name,
        document_config,
        slot_plan,
        js_bundle,
        js_url,
        wasm_url,
        wasm_bytes,
    } = input;

    let bootstrap_js = generate_wasm_bootstrap_js(
        js_bundle,
        &plan.js_entry_slot_ids,
        &plan.js_start_invocation,
        wasm_url,
    );
    let html = render_wasm_html_document(
        document_config,
        slot_plan,
        route,
        project_name,
        entry_fragment_html,
        js_url,
    )?;

    Ok(HtmlWasmArtifacts {
        wasm_bytes,
        bootstrap_js,
        html,
    })
}
fn render_wasm_html_document(
    document_config: &HtmlDocumentConfig,
    slot_plan: &HtmlSlotPlan,
    route: &CanonicalPageRoute,
    project_name: &str,
    entry_fragment_html: &str,
    js_url: &str,
) -> Result<String, InfrastructureFailure> {
    render_html_document_shell(HtmlDocumentShellInput {
        config: document_config,
        slot_plan,
        route,
        project_name,
        body_html: entry_fragment_html.to_string(),
        script_html: format!("<script src=\"{js_url}\"></script>\n"),
        import_map_html: None,
    })
}

fn build_debug_outputs(
    plan: &HtmlWasmBuildPlan,
    artifacts: &HtmlWasmArtifacts,
) -> HtmlWasmDebugOutputs {
    // Build deterministic debug text so golden-style comparisons stay stable when enabled.
    let mut debug = HtmlWasmDebugOutputs::default();

    let mut plan_summary = String::new();
    let _ = writeln!(
        plan_summary,
        "HTML Wasm build plan: runtime_slots={} requested_exports={}",
        plan.js_entry_slot_ids.len(),
        plan.export_plan.function_exports.len()
    );
    let _ = writeln!(
        plan_summary,
        "start_invocation: {}",
        plan.js_start_invocation
    );
    debug.plan_summary = Some(plan_summary);

    let helper = &plan.export_plan.helper_exports;
    debug.helper_exports_summary = Some(format!(
        "helper_exports: memory={} moth_str_ptr={} moth_str_len={} moth_vec_new={} moth_vec_push={} moth_vec_len={} moth_vec_get={} moth_release={}",
        helper.export_memory,
        helper.export_str_ptr,
        helper.export_str_len,
        helper.export_vec_new,
        helper.export_vec_push,
        helper.export_vec_len,
        helper.export_vec_get,
        helper.export_release
    ));

    debug.artifact_summary = Some(format!(
        "artifacts: html_bytes={} js_bytes={} wasm_bytes={}",
        artifacts.html.len(),
        artifacts.bootstrap_js.len(),
        artifacts.wasm_bytes.len()
    ));

    debug
}

fn emit_debug_outputs_if_enabled(debug: &HtmlWasmDebugOutputs) {
    // Toggle-gated debug printing keeps normal builds deterministic and quiet.
    // Uses stderr so debug output does not pollute stdout for downstream tooling.
    if SHOW_HTML_WASM_PLAN && let Some(text) = &debug.plan_summary {
        eprintln!("{text}");
    }
    if SHOW_HTML_WASM_EXPORTS && let Some(text) = &debug.helper_exports_summary {
        eprintln!("{text}");
    }
    if SHOW_HTML_WASM_EXPORTS && let Some(text) = &debug.artifact_summary {
        eprintln!("{text}");
    }
}

#[cfg(test)]
#[path = "tests/artifacts_tests.rs"]
mod tests;
