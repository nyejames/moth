//! Generated HTML JS glue for provider-created exports and trusted Core Wasm adapters.
//!
//! Emits the ES module wrappers called by the JavaScript backend. JavaScript exports use static
//! imports. Scalar Wasm exports await their registered assets in the same module, so the page's
//! existing import preamble establishes readiness before its synchronous calls.

mod exports;
mod import_map;
mod paths;
mod runtime_modules;
mod source;
mod wasm;

pub(crate) use paths::{is_glue_module_output_path, planned_runtime_module_output_paths};
pub(crate) use runtime_modules::emit_build_runtime_modules;

use crate::backends::js::external_module_export_glue_function_name;
use crate::build_system::build::{FileKind, OutputFile};
use crate::builder_surface::core_packages::scalar_files::ScalarWatAdapter;
use crate::builder_surface::external_import_providers::provider::PreparedWasmAsset;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::external_packages::{
    ExternalFunctionId, ExternalPackageId, ExternalPackageRegistry,
};
use crate::compiler_frontend::module_compilation::{Module, ModuleExternalImport};
use crate::projects::html_project::document_base::{DocumentBase, relative_url};
use crate::projects::html_project::external_wat::math;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

/// Result of generating glue for a single compiled module.
///
/// WHAT: carries any emitted glue files and the import preamble that must be prepended to the
///       JS bundle so it can call the generated wrapper functions.
/// WHY: the caller (JS-only HTML path) decides how to embed the bundle and imports together.
pub(crate) struct ModuleGlueResult<'a> {
    /// Only imports actually referenced after JS lowering, in entry order.
    pub required_imports: Vec<&'a ModuleExternalImport>,
    pub required_core_wasm: Vec<&'static PreparedWasmAsset>,
    /// Additional JS output files to emit (glue modules).
    pub glue_output_files: Vec<OutputFile>,
    /// Optional `import { ... } from "...";` statement to prepend to the bundle.
    pub bundle_import_preamble: Option<String>,
    /// Optional import-map HTML to inject before module scripts.
    pub import_map_html: Option<String>,
}

/// Generates glue and import-map HTML for a page's emitted external calls.
/// Core adapters are already resolved in each caller's issuing registry and no longer
/// need the external function IDs used for ordinary module export glue.
pub(crate) fn generate_module_glue<'a>(
    module: &Module,
    external_imports: &'a [ModuleExternalImport],
    referenced_external_functions: &HashSet<ExternalFunctionId>,
    registry: &ExternalPackageRegistry,
    core_wasm_adapters: &BTreeSet<ScalarWatAdapter>,
    page_base: &DocumentBase,
    release_build: bool,
) -> Result<ModuleGlueResult<'a>, InfrastructureFailure> {
    let mut required_packages = HashSet::new();
    let referenced_exports = exports::collect_referenced_exports(
        module,
        external_imports,
        referenced_external_functions,
        registry,
        &mut required_packages,
    )?;
    let required_imports: Vec<_> = external_imports
        .iter()
        .filter(|import| required_packages.contains(&import.package_id))
        .collect();
    if referenced_exports.is_empty() && core_wasm_adapters.is_empty() {
        return Ok(ModuleGlueResult {
            required_imports,
            required_core_wasm: Vec::new(),
            glue_output_files: Vec::new(),
            bundle_import_preamble: None,
            import_map_html: None,
        });
    }

    // Build a map from package ID to its emitted asset path so glue can import it.
    // WHY: paths must be relative to the glue module, not the HTML document, because
    //      the browser resolves ES module imports relative to the importing module's URL.
    let package_asset_paths = build_package_asset_path_map(required_imports.iter().copied())?;

    let core_wasm_modules = build_core_wasm_modules(core_wasm_adapters)?;
    let glue_source = source::generate_glue_module_source(
        &referenced_exports,
        &package_asset_paths,
        &core_wasm_modules,
        release_build,
    )?;

    let glue_output_path = paths::glue_module_output_path(&glue_source);

    let glue_output_file = OutputFile::new(glue_output_path.clone(), FileKind::Js(glue_source));

    let glue_import_path = page_base.url_to(&glue_output_path)?;
    let glue_names: Vec<String> = referenced_exports
        .iter()
        .map(|exp| external_module_export_glue_function_name(exp.function_id))
        .chain(
            core_wasm_adapters
                .iter()
                .map(|adapter| adapter.wrapper_name()),
        )
        .collect();

    let import_preamble = format!(
        "import {{ {} }} from \"{}\";\n",
        glue_names.join(", "),
        glue_import_path
    );

    let import_map_html =
        import_map::build_import_map_html(required_imports.iter().copied(), page_base)?;

    Ok(ModuleGlueResult {
        required_imports,
        required_core_wasm: core_wasm_modules
            .into_values()
            .map(|module| module.asset)
            .collect(),
        glue_output_files: vec![glue_output_file],
        bundle_import_preamble: Some(import_preamble),
        import_map_html,
    })
}

enum RuntimeAssetPath<'a> {
    JavaScript(String),
    Wasm {
        module_url: String,
        helper_url: Option<String>,
        prepared: &'a PreparedWasmAsset,
    },
}

/// One shipped assembly serves all selected operations at this scalar width.
struct CoreWasmModule {
    asset: &'static PreparedWasmAsset,
    url: String,
    adapters: Vec<ScalarWatAdapter>,
}

fn build_core_wasm_modules(
    adapters: &BTreeSet<ScalarWatAdapter>,
) -> Result<BTreeMap<FixedScalar, CoreWasmModule>, InfrastructureFailure> {
    let mut modules = BTreeMap::<_, CoreWasmModule>::new();
    let glue_directory = Path::new(paths::GLUE_OUTPUT_DIR);
    for &adapter in adapters {
        match modules.entry(adapter.scalar()) {
            Entry::Occupied(mut entry) => entry.get_mut().adapters.push(adapter),
            Entry::Vacant(entry) => {
                let asset = math::asset(adapter);
                entry.insert(CoreWasmModule {
                    asset,
                    url: versioned_wasm_url(glue_directory, asset)?,
                    adapters: vec![adapter],
                });
            }
        }
    }
    Ok(modules)
}

/// Resolves asset URLs relative to the glue module, not the page that imports it.
fn build_package_asset_path_map<'a>(
    external_imports: impl IntoIterator<Item = &'a ModuleExternalImport>,
) -> Result<HashMap<ExternalPackageId, RuntimeAssetPath<'a>>, InfrastructureFailure> {
    let mut map = HashMap::new();
    let glue_directory = Path::new(paths::GLUE_OUTPUT_DIR);

    for external_import in external_imports {
        let Some(asset) = &external_import.runtime_asset else {
            continue;
        };
        let path = match (asset.asset_kind.as_str(), &asset.wasm) {
            ("js", _) => {
                let output_path = Path::new(asset.origin.logical_path().as_str());
                RuntimeAssetPath::JavaScript(relative_url(glue_directory, output_path)?)
            }
            ("wasm", Some(prepared)) => RuntimeAssetPath::Wasm {
                module_url: versioned_wasm_url(glue_directory, prepared)?,
                helper_url: prepared
                    .helper
                    .as_deref()
                    .map(|helper| versioned_wasm_url(glue_directory, helper))
                    .transpose()?,
                prepared,
            },
            _ => continue,
        };
        map.insert(external_import.package_id, path);
    }

    Ok(map)
}

fn versioned_wasm_url(
    glue_directory: &Path,
    asset: &PreparedWasmAsset,
) -> Result<String, InfrastructureFailure> {
    let url = relative_url(glue_directory, &asset.output_path)?;
    // Output names stay stable. The prepared fingerprint versions both browser fetches and the
    // content-addressed glue, including when only a root's helper changes.
    Ok(format!("{url}?v={:016x}", asset.fingerprint))
}

#[cfg(test)]
#[path = "../tests/runtime_glue_tests.rs"]
mod tests;
