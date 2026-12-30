//! HTML builder JavaScript rendering path, including hosted scalar Wasm assets.
//!
//! Owns HIR -> JS lowering and inline HTML assembly, not direct Wasm lowering.
//!
//! HTML-JS lifecycle contract (in emission order):
//!   1. Static entry fragments are emitted as raw HTML in source order.
//!   2. Runtime fragment slots are emitted as `<div id="moth-slot-N">` placeholders.
//!   3. The compiled JS bundle is embedded in an inline `<script>` block.
//!      The bundle content is escaped so it cannot contain a raw `</script>` sequence
//!      that would prematurely close the script tag.
//!   4. The generated caller invokes entry `start()` once and inserts runtime fragments
//!      only after success, filling each slot in source order. Optional host hooks receive
//!      returned Error details or structurally classified startup faults. Release pages append
//!      fixed failure text without publishing application error data or replacing static HTML.

use crate::backends::js::{
    ENTRY_FAILURE_NOTICE, JsLoweringConfig, ScalarHelperDemands, lower_hir_to_js,
};
use crate::build_system::build::{FileKind, OutputFile, ProjectLinkedModule};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::hir::ids::FunctionId;
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::module_compilation::{ModuleExternalImport, ResolvedConstFragment};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::projects::html_project::compile_input::HtmlModuleCompileInput;
use crate::projects::html_project::document_config::HtmlDocumentConfig;
use crate::projects::html_project::document_shell::{
    HtmlDocumentShellInput, render_html_document_shell,
};
use crate::projects::html_project::external_js::runtime_emission_plan::HtmlExternalRuntimeEmissionPlan;
use crate::projects::html_project::external_js::runtime_glue::{
    ModuleGlueResult, generate_module_glue,
};
use crate::projects::html_project::html_slot_plan::HtmlSlotPlan;
use crate::projects::html_project::output_plan::CanonicalPageRoute;
use crate::projects::html_project::structural_url_renderer::StructuralUrlRenderer;
use crate::timing_scope;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

/// Fixed release fallback, inserted as text rather than application HTML.
pub(crate) const RELEASE_ENTRY_FAILURE_NOTICE: &str = "This page could not start.";

/// Reporting is best-effort: hostile thrown values and host hooks must not replace the fault.
/// Both startup wrappers rethrow `error` after this snippet and their own host logging.
pub(crate) fn append_startup_fault_report(output: &mut String, indent: &str) {
    output.push_str(&format!(
        "{indent}try {{\n\
         {indent}  if (typeof globalThis.__moth_record_startup_fault === \"function\") {{\n\
         {indent}    let category = \"startup_fault\";\n\
         {indent}    try {{\n\
         {indent}      if (error !== null && typeof error === \"object\" && error.__moth_assertion === true) category = \"assertion\";\n\
         {indent}    }} catch (_) {{}}\n\
         {indent}    globalThis.__moth_record_startup_fault(category, error);\n\
         {indent}  }}\n\
         {indent}}} catch (_) {{}}\n"
    ));
}

/// Inputs for rendering a JS-backed HTML document.
///
/// WHAT: groups all data needed to produce the final HTML document from a lowered JS module.
/// WHY: a named input bundle keeps call sites readable and the parameter contract stable as
/// fields evolve.
pub(crate) struct HtmlDocumentRenderInput<'a> {
    pub hir_module: &'a HirModule,
    pub slot_plan: &'a HtmlSlotPlan,
    pub const_fragments: &'a [ResolvedConstFragment],
    pub structural_url_renderer: &'a StructuralUrlRenderer<'a>,
    pub document_config: &'a HtmlDocumentConfig,
    pub route: &'a CanonicalPageRoute,
    pub project_name: &'a str,
    pub js_bundle: &'a str,
    /// Optional module import preamble emitted before the bundle in the same script.
    pub import_preamble: Option<&'a str>,
    pub function_names: &'a HashMap<FunctionId, String>,
    /// Lowering-owned fact from the emitted start's HIR return type.
    pub start_is_fallible: bool,
    pub release_build: bool,
    pub entry_runtime_fragment_count: usize,
    /// Optional import-map HTML to inject into `<head>` before module scripts.
    pub import_map_html: Option<String>,
    /// Whether the runtime bundle must be emitted as an ES module script.
    pub use_module_script: bool,
}

/// Complete JS-only compilation input for one entry and its linked module selection.
pub(crate) struct HtmlJsCompileInput<'a> {
    pub(crate) external_imports: &'a [ModuleExternalImport],
    pub(crate) linked_modules: &'a [ProjectLinkedModule<'a>],
    pub(crate) source_function_names: Arc<
        std::collections::HashMap<
            crate::compiler_frontend::semantic_identity::OriginFunctionId,
            String,
        >,
    >,
    pub(crate) module_private_function_names: Arc<
        std::collections::HashMap<
            crate::compiler_frontend::semantic_identity::ModulePrivateExecutableIdentity,
            String,
        >,
    >,
    /// Generated symbol lookup for the entry module's project boundary.
    pub(crate) generated_function_names: Arc<
        std::collections::HashMap<
            crate::compiler_frontend::semantic_identity::GeneratedFunctionIdentity,
            String,
        >,
    >,
    /// Every generated symbol name assigned to this compilation, in deterministic order.
    pub(crate) all_generated_function_names: Arc<Vec<String>>,
    pub(crate) structural_url_renderer: &'a StructuralUrlRenderer<'a>,
    pub(crate) compile_input: &'a HtmlModuleCompileInput<'a>,
    pub(crate) route: &'a CanonicalPageRoute,
}

/// Compiles one module through the JS-only HTML builder path.
///
/// WHAT: lowers HIR to JS and embeds the JS with runtime slot hydration into HTML.
/// WHY: this preserves existing builder behavior when `--html-wasm` is not enabled.
pub(crate) fn compile_html_module_js(
    input: HtmlJsCompileInput<'_>,
    string_table: &StringTable,
    runtime_plan: &mut HtmlExternalRuntimeEmissionPlan,
) -> Result<Vec<OutputFile>, InfrastructureFailure> {
    let HtmlJsCompileInput {
        external_imports,
        linked_modules,
        source_function_names,
        module_private_function_names,
        generated_function_names,
        all_generated_function_names,
        structural_url_renderer,
        compile_input: input,
        route,
    } = input;
    let module = input.module;
    let executable = &module.executable;
    let entry_registry = &module.link_facts.external_package_registry;
    let structural_string_urls = structural_url_renderer.lowering_map(
        &executable.resource_table,
        input.reachability,
        string_table,
    )?;
    let mut js_lowering_config = JsLoweringConfig::html_page_bundle(
        input.build_profile.is_release(),
        Arc::clone(entry_registry),
        input.reachability.backend_selection().clone(),
        Arc::clone(&source_function_names),
        Arc::clone(&module_private_function_names),
        Arc::clone(&generated_function_names),
    )
    .with_structural_string_urls(Arc::clone(&structural_string_urls))
    .with_borrow_facts(executable.borrow_analysis.borrow_facts());
    js_lowering_config.shared_runtime_prelude = !linked_modules.is_empty();

    let mut js_module = {
        timing_scope!(
            timing_guard_backend_js_lower_entry,
            crate::timing::TimingMetric::BackendJsLowerEntry
        );
        lower_hir_to_js(
            &executable.hir,
            &executable.numeric_proofs,
            string_table,
            js_lowering_config,
            &executable.type_environment,
            &executable.path_table,
        )?
    };

    // Numeric proofs may prune additional edges during JS lowering. Resolve only emitted
    // calls in their issuing registry, selecting Wasm before either source of JS glue.
    let mut core_wasm_adapters = BTreeSet::new();
    let mut scalar_helpers = ScalarHelperDemands::default();
    let mut keep_js_reference = |registry: &ExternalPackageRegistry, id| {
        if let Some(adapter) = registry.scalar_wat_adapter(id) {
            core_wasm_adapters.insert(adapter);
            return false;
        }
        // The unlinked lowerer already emitted its own JS helpers.
        linked_modules.is_empty() || !scalar_helpers.record_reference(registry, id)
    };
    js_module
        .referenced_external_functions
        .retain(|&id| keep_js_reference(entry_registry, id));

    if !linked_modules.is_empty() {
        let mut isolated_modules = Vec::with_capacity(linked_modules.len() + 1);
        for linked in linked_modules {
            let linked_registry = &linked.module.link_facts.external_package_registry;
            let linked_structural_string_urls = structural_url_renderer.lowering_map(
                &linked.module.executable.resource_table,
                linked.reachability,
                string_table,
            )?;
            let mut linked_config = JsLoweringConfig::html_page_bundle(
                input.build_profile.is_release(),
                Arc::clone(linked_registry),
                linked.reachability.backend_selection().clone(),
                Arc::clone(&source_function_names),
                Arc::clone(&module_private_function_names),
                Arc::clone(&linked.generated_function_names),
            )
            .with_structural_string_urls(linked_structural_string_urls)
            .with_borrow_facts(linked.module.executable.borrow_analysis.borrow_facts());
            linked_config.shared_runtime_prelude = true;
            let linked_js = {
                timing_scope!(
                    timing_guard_backend_js_lower_linked,
                    crate::timing::TimingMetric::BackendJsLowerLinked
                );
                lower_hir_to_js(
                    &linked.module.executable.hir,
                    &linked.module.executable.numeric_proofs,
                    string_table,
                    linked_config,
                    &linked.module.executable.type_environment,
                    &linked.module.executable.path_table,
                )?
            };
            let exported_names = linked
                .module
                .executable
                .hir
                .function_ids_by_origin
                .values()
                .chain(
                    linked
                        .module
                        .executable
                        .hir
                        .function_ids_by_private_origin
                        .values(),
                )
                .chain(
                    linked
                        .module
                        .executable
                        .hir
                        .function_ids_by_generated
                        .values(),
                )
                .filter_map(|function_id| linked_js.function_name_by_id.get(function_id).cloned())
                .collect::<Vec<_>>();
            isolated_modules.push((linked_js.source, exported_names));
            js_module.referenced_external_functions.extend(
                linked_js
                    .referenced_external_functions
                    .into_iter()
                    .filter(|&id| keep_js_reference(linked_registry, id)),
            );
        }
        let hir = &executable.hir;
        let mut entry_exported_names = hir
            .function_ids_by_origin
            .values()
            .chain(hir.function_ids_by_private_origin.values())
            .chain(hir.function_ids_by_generated.values())
            .filter_map(|function_id| js_module.function_name_by_id.get(function_id).cloned())
            .collect::<Vec<_>>();
        if let Some(start_name) = hir
            .start_function
            .and_then(|function_id| js_module.function_name_by_id.get(&function_id).cloned())
        {
            entry_exported_names.push(start_name);
        }
        if js_module.start_is_fallible {
            // The generated caller lives outside the entry's isolated runtime prelude.
            entry_exported_names.push("__moth_error_code".to_owned());
            entry_exported_names.push("__moth_error_message".to_owned());
        }
        isolated_modules.push((std::mem::take(&mut js_module.source), entry_exported_names));
        js_module.source = assemble_isolated_module_sources(
            isolated_modules,
            source_function_names
                .values()
                .chain(module_private_function_names.values())
                .chain(all_generated_function_names.iter())
                .cloned(),
        );
        scalar_helpers.emit_shared(&mut js_module.source, input.build_profile.is_release());
    }

    let glue_result = generate_module_glue(
        module,
        external_imports,
        &js_module.referenced_external_functions,
        entry_registry,
        &core_wasm_adapters,
        structural_url_renderer.base(),
        input.build_profile.is_release(),
    )?;

    let ModuleGlueResult {
        required_imports,
        required_core_wasm,
        glue_output_files,
        bundle_import_preamble,
        import_map_html,
    } = glue_result;
    runtime_plan.require_imports(required_imports);
    for asset in required_core_wasm {
        runtime_plan.require_core_wasm(asset);
    }
    let use_module_script = bundle_import_preamble.is_some();

    let html = render_html_document(&HtmlDocumentRenderInput {
        hir_module: &executable.hir,
        slot_plan: input.slot_plan,
        const_fragments: input.const_fragments,
        structural_url_renderer,
        document_config: input.document_config,
        route,
        project_name: input.project_name,
        js_bundle: &js_module.source,
        import_preamble: bundle_import_preamble.as_deref(),
        function_names: &js_module.function_name_by_id,
        start_is_fallible: js_module.start_is_fallible,
        release_build: input.build_profile.is_release(),
        entry_runtime_fragment_count: input.root_activity.runtime_fragment_count,
        import_map_html,
        use_module_script,
    })?;

    let mut output_files = Vec::with_capacity(1 + glue_output_files.len());
    output_files.push(OutputFile::new(
        route.logical_html_path.clone(),
        FileKind::Html(html),
    ));
    output_files.extend(glue_output_files);

    Ok(output_files)
}

fn assemble_isolated_module_sources(
    modules: Vec<(String, Vec<String>)>,
    source_function_names: impl Iterator<Item = String>,
) -> String {
    let mut shared_names = source_function_names.collect::<Vec<_>>();
    shared_names.extend(
        modules
            .iter()
            .flat_map(|(_, exported_names)| exported_names.iter().cloned()),
    );
    shared_names.sort();
    shared_names.dedup();

    let mut source = String::from(crate::backends::js::JS_TEXT_CELL_SET);
    if !shared_names.is_empty() {
        source.push_str("let ");
        source.push_str(&shared_names.join(", "));
        source.push_str(";\n");
    }

    for (module_source, mut exported_names) in modules {
        exported_names.sort();
        exported_names.dedup();
        if exported_names.is_empty() {
            source.push_str("(() => {\n");
            source.push_str(&module_source);
            source.push_str("\n})();\n");
            continue;
        }

        source.push_str("({ ");
        source.push_str(&exported_names.join(", "));
        source.push_str(" } = (() => {\n");
        source.push_str(&module_source);
        source.push_str("\nreturn { ");
        source.push_str(&exported_names.join(", "));
        source.push_str(" };\n})());\n");
    }

    source
}

/// Renders entry-file start fragments into static HTML and an ordered list of slot IDs.
///
/// WHAT: merges const fragments (with runtime insertion indices) and runtime slot placeholders
/// into source-order HTML. Returns slot IDs so the bootstrap script can fill them in order.
/// WHY: source order requires interleaving const strings at their indexed positions
///      relative to runtime slots, resolving structural pieces against the consuming page
///      document's output context.
pub(crate) fn render_entry_fragments(
    const_fragments: &[ResolvedConstFragment],
    slot_count: usize,
    structural_url_renderer: &StructuralUrlRenderer<'_>,
) -> Result<(String, Vec<String>), InfrastructureFailure> {
    let mut html = String::new();
    let mut slot_ids: Vec<String> = Vec::new();
    let mut runtime_index = 0usize;

    // Sort body fragments by runtime_insertion_index to handle them in order. Named builder
    // contributions remain in the module artefact for builder interpretation but never render
    // into the default body lane.
    let mut sorted_const: Vec<(usize, String)> = const_fragments
        .iter()
        .filter(|fragment| fragment.destination.is_body())
        .map(|fragment| {
            fragment
                .value
                .require_text()
                .and_then(|value| structural_url_renderer.render_owned(value))
                .map(|text| (fragment.runtime_insertion_index, text))
        })
        .collect::<Result<_, _>>()?;
    sorted_const.sort_by_key(|(idx, _)| *idx);

    let mut const_iter = sorted_const.iter().peekable();

    // Emit const fragments with insertion_index == 0 (before any runtime slots).
    while let Some((_, html_str)) = const_iter.next_if(|(idx, _)| *idx == runtime_index) {
        html.push_str(html_str);
        html.push('\n');
    }

    // Interleave runtime slots and const fragments.
    for _ in 0..slot_count {
        let slot_id = format!("moth-slot-{runtime_index}");
        html.push_str(&format!("<div id=\"{slot_id}\"></div>\n"));
        slot_ids.push(slot_id);
        runtime_index += 1;

        // Emit any const fragments whose insertion_index matches this runtime slot position.
        while let Some((_, html_str)) = const_iter.next_if(|(idx, _)| *idx == runtime_index) {
            html.push_str(html_str);
            html.push('\n');
        }
    }

    // Emit any remaining const fragments after all runtime slots.
    for (_, html_str) in const_iter {
        html.push_str(html_str);
        html.push('\n');
    }

    Ok((html, slot_ids))
}

pub(crate) fn render_html_document(
    input: &HtmlDocumentRenderInput<'_>,
) -> Result<String, InfrastructureFailure> {
    let (body_html, slot_ids) = render_entry_fragments(
        input.const_fragments,
        input.entry_runtime_fragment_count,
        input.structural_url_renderer,
    )?;
    let start_function = input
        .hir_module
        .require_start_function("HTML document rendering")?;
    let Some(start_function_name) = input.function_names.get(&start_function) else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            format!(
                "HTML builder could not resolve start function {:?}",
                start_function
            ),
        ));
    };

    let script_html = render_runtime_bootstrap_script_html(
        start_function_name,
        input.js_bundle,
        input.import_preamble,
        &slot_ids,
        input.use_module_script,
        input.start_is_fallible,
        input.release_build,
    );

    render_html_document_shell(HtmlDocumentShellInput {
        config: input.document_config,
        slot_plan: input.slot_plan,
        route: input.route,
        project_name: input.project_name,
        body_html,
        script_html,
        import_map_html: input.import_map_html.clone(),
    })
}

fn render_runtime_bootstrap_script_html(
    start_function_name: &str,
    js_bundle: &str,
    import_preamble: Option<&str>,
    slot_ids: &[String],
    is_module_script: bool,
    start_is_fallible: bool,
    release_build: bool,
) -> String {
    debug_assert!(
        is_module_script || import_preamble.is_none(),
        "an import preamble requires a module script"
    );

    if is_module_script {
        // Emit a single module script so ES module imports are valid and share scope with
        // the bootstrap code.
        let mut html = String::new();
        html.push_str("<script type=\"module\">\n");
        if let Some(preamble) = import_preamble {
            // The two slices share one script body, so a `</` split across their seam must
            // still be escaped. Emit that one boundary match without joining the slices, then
            // stream both remainders through the ordinary helper.
            if let (Some(preamble), Some(bundle)) =
                (preamble.strip_suffix('<'), js_bundle.strip_prefix('/'))
            {
                push_escaped_inline_script(&mut html, preamble);
                html.push_str("<\\/");
                push_escaped_inline_script(&mut html, bundle);
            } else {
                push_escaped_inline_script(&mut html, preamble);
                push_escaped_inline_script(&mut html, js_bundle);
            }
        } else {
            push_escaped_inline_script(&mut html, js_bundle);
        }
        html.push('\n');
        html.push_str("(function () {\n");
        append_runtime_bootstrap(
            &mut html,
            start_function_name,
            slot_ids,
            "  ",
            start_is_fallible,
            release_build,
        );
        html.push_str("})();\n");
        html.push_str("</script>\n");
        html
    } else {
        // Classic script path: emit bundle and bootstrap in separate inline scripts.
        let mut html = String::new();
        html.push_str("<script>\n");
        push_escaped_inline_script(&mut html, js_bundle);
        html.push_str("\n</script>\n");
        html.push_str("<script>\n");
        html.push_str("(function () {\n");
        append_runtime_bootstrap(
            &mut html,
            start_function_name,
            slot_ids,
            "  ",
            start_is_fallible,
            release_build,
        );
        html.push_str("})();\n");
        html.push_str("</script>\n");
        html
    }
}

fn append_runtime_bootstrap(
    html: &mut String,
    start_function_name: &str,
    slot_ids: &[String],
    indent: &str,
    start_is_fallible: bool,
    release_build: bool,
) {
    html.push_str(&format!("{indent}try {{\n"));
    append_startup_lifecycle(
        html,
        start_function_name,
        slot_ids,
        &format!("{indent}  "),
        start_is_fallible,
        release_build,
    );
    html.push_str(&format!("{indent}}} catch (error) {{\n"));
    append_startup_fault_report(html, &format!("{indent}  "));
    html.push_str(&format!("{indent}  throw error;\n{indent}}}\n"));
}

fn append_startup_lifecycle(
    html: &mut String,
    start_function_name: &str,
    slot_ids: &[String],
    indent: &str,
    start_is_fallible: bool,
    release_build: bool,
) {
    if start_is_fallible {
        // Failure has no success slot: branch before reading or publishing any fragments.
        html.push_str(&format!(
            "{indent}var moth_result = {start_function_name}();\n"
        ));
        html.push_str(&format!("{indent}if (moth_result.tag !== \"ok\") {{\n"));
        html.push_str(&format!(
            "{indent}  if (typeof globalThis.__moth_record_entry_failure === \"function\") {{\n\
             {indent}    var moth_error = moth_result.value;\n\
             {indent}    globalThis.__moth_record_entry_failure(__moth_error_code(moth_error), __moth_error_message(moth_error));\n\
             {indent}  }}\n"
        ));
        html.push_str(&format!(
            "{indent}  if (typeof process !== \"undefined\" && process.stderr) {{\n\
             {indent}    process.stderr.write({ENTRY_FAILURE_NOTICE:?});\n\
             {indent}    process.exitCode = 1;\n\
             {indent}  }}\n"
        ));
        if release_build {
            html.push_str(&format!(
                "{indent}  if (typeof document !== \"undefined\" && document.body && document.createTextNode) {{\n\
                 {indent}    document.body.appendChild(document.createTextNode({RELEASE_ENTRY_FAILURE_NOTICE:?}));\n\
                 {indent}  }}\n"
            ));
        }
        html.push_str(&format!("{indent}  return;\n{indent}}}\n"));
        if slot_ids.is_empty() {
            return;
        }
    } else if slot_ids.is_empty() {
        html.push_str(&format!(
            "{indent}if (typeof {start_function_name} === \"function\") {start_function_name}();\n"
        ));
        return;
    }

    // Fragments remain staged until the single start invocation succeeds.
    if start_is_fallible {
        html.push_str(&format!("{indent}var moth_frags = moth_result.value;\n"));
    } else {
        html.push_str(&format!(
            "{indent}var moth_frags = {start_function_name}();\n"
        ));
    }
    html.push_str(&format!("{indent}var moth_slots = [\n"));
    for slot_id in slot_ids {
        html.push_str(&format!("{indent}  \"{slot_id}\",\n"));
    }
    html.push_str(&format!("{indent}];\n"));
    html.push_str(&format!(
        "{indent}for (var i = 0; i < moth_slots.length; i++) {{\n"
    ));
    html.push_str(&format!(
        "{indent}  var el = document.getElementById(moth_slots[i]);\n"
    ));
    html.push_str(&format!(
        "{indent}  if (!el) throw new Error(\"Missing runtime mount slot: \" + moth_slots[i]);\n"
    ));

    html.push_str(&format!(
        "{indent}  el.insertAdjacentHTML(\"beforeend\", moth_frags[i] || \"\");\n"
    ));

    html.push_str(&format!("{indent}}}\n"));
}

/// Pushes JS source into an HTML `<script>` body while escaping every `</` occurrence.
///
/// WHAT: replaces every `</` with `<\/` directly in the destination buffer.
/// WHY: a raw `</script>` anywhere in an inlined JS bundle, including inside string literals or
/// comments, causes the browser to terminate the script tag early and corrupt the page.
/// `<\/` is a valid JS string escape sequence equivalent to `</`, so the JS semantics are
/// preserved while the HTML parser sees a harmless non-tag sequence. Writing into the final
/// buffer avoids a complete intermediate copy of the bundle, including when no match exists.
fn push_escaped_inline_script(html: &mut String, js: &str) {
    let mut remaining = js;
    while let Some(close_index) = remaining.find("</") {
        html.push_str(&remaining[..close_index]);
        html.push_str("<\\/");
        remaining = &remaining[close_index + 2..];
    }
    html.push_str(remaining);
}

#[cfg(test)]
#[path = "tests/js_path_tests.rs"]
mod tests;
