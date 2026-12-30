//! Import-map HTML generation for HTML JS runtime modules.
//!
//! WHAT: produces a `<script type="importmap">` that maps bare runtime module specifiers to
//!       their emitted files.
//! WHY: provider-created JS assets and emitted runtime modules use bare imports like
//!      `@moth/runtime`; the import map lets the browser resolve them.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::module_compilation::ModuleExternalImport;
use crate::projects::html_project::document_base::DocumentBase;
use crate::projects::html_project::external_js::runtime_glue::paths::runtime_module_output_path;

/// Build import-map HTML for bare runtime specifiers.
///
/// WHAT: produces a `<script type="importmap">` that maps registered core module specifiers
///       to their emitted files, already percent-encoded for direct JSON/HTML embedding.
/// WHY: provider-created JS assets use bare imports like
///      `import {{ mothOk }} from "@moth/runtime";`;
///      the import map lets the browser resolve those without rewriting user files.
///
/// Returns an error when a runtime module path cannot be rendered as an encoded browser specifier.
pub(super) fn build_import_map_html<'a>(
    external_imports: impl IntoIterator<Item = &'a ModuleExternalImport>,
    page_base: &DocumentBase,
) -> Result<Option<String>, InfrastructureFailure> {
    let mut entries: Vec<(String, String)> = Vec::new();

    for external_import in external_imports {
        for runtime_import in &external_import.required_runtime_imports {
            let runtime_path = runtime_module_output_path(&runtime_import.module_name);
            entries.push((
                runtime_import.module_name.clone(),
                page_base.url_to(&runtime_path)?,
            ));
        }
    }

    if entries.is_empty() {
        return Ok(None);
    }

    // Deduplicate by specifier.
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries.dedup_by(|a, b| a.0 == b.0);

    let mut map_json = String::from("{\n  \"imports\": {\n");
    for (index, (specifier, path)) in entries.iter().enumerate() {
        if index > 0 {
            map_json.push_str(",\n");
        }
        map_json.push_str(&format!("    \"{specifier}\": \"{path}\""));
    }
    map_json.push_str("\n  }\n}");

    Ok(Some(format!(
        "<script type=\"importmap\">\n{map_json}\n</script>\n"
    )))
}
