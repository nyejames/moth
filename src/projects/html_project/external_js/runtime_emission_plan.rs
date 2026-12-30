//! Build-level delivery of provider assets and Core kernels selected by page lowering.
//! Source validation and the entry import union precede proof-based handler pruning.
//! Only the surviving calls require runtime files, wrappers or import-map entries.

use crate::builder_surface::external_import_providers::provider::{
    PreparedWasmAsset, RuntimeAssetIdentity,
};
use crate::compiler_frontend::module_compilation::ModuleExternalImport;
use crate::compiler_frontend::paths::resource_identity::StableResourceOriginId;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct HtmlExternalRuntimeEmissionPlan {
    /// JS runtime assets keyed by stable provider-owned origin.
    ///
    /// Only `asset_kind == "js"` assets are included, preserving current backend behavior.
    js_assets: BTreeMap<StableResourceOriginId, RuntimeAssetIdentity>,

    /// Keep provider origins distinct through conflict checking. The registered leaf is
    /// shared even across different providers and entries.
    wasm_modules: BTreeMap<StableResourceOriginId, RuntimeAssetIdentity>,
    core_wasm: BTreeMap<&'static std::path::Path, &'static PreparedWasmAsset>,

    /// Required runtime module specifiers, e.g. `"@moth/runtime"`.
    runtime_module_specifiers: BTreeSet<String>,
}

impl HtmlExternalRuntimeEmissionPlan {
    #[cfg(test)]
    pub(crate) fn from_import_sets<'a>(
        import_sets: impl IntoIterator<Item = &'a [ModuleExternalImport]>,
    ) -> Self {
        let mut plan = Self::default();
        plan.require_imports(import_sets.into_iter().flatten());
        plan
    }

    pub(crate) fn require_imports<'a>(
        &mut self,
        imports: impl IntoIterator<Item = &'a ModuleExternalImport>,
    ) {
        for import in imports {
            if let Some(asset) = &import.runtime_asset {
                let assets = match asset.asset_kind.as_str() {
                    "js" => Some(&mut self.js_assets),
                    "wasm" => Some(&mut self.wasm_modules),
                    _ => None,
                };
                if let Some(assets) = assets {
                    assets
                        .entry(asset.origin.clone())
                        .or_insert_with(|| asset.clone());
                }
            }
            for requirement in &import.required_runtime_imports {
                self.runtime_module_specifiers
                    .insert(requirement.module_name.clone());
            }
        }
    }

    pub(crate) fn js_assets(&self) -> &BTreeMap<StableResourceOriginId, RuntimeAssetIdentity> {
        &self.js_assets
    }

    pub(crate) fn require_core_wasm(&mut self, asset: &'static PreparedWasmAsset) {
        self.core_wasm.insert(&asset.output_path, asset);
    }

    pub(crate) fn wasm_assets(
        &self,
    ) -> impl Iterator<Item = (&PreparedWasmAsset, Option<&RuntimeAssetIdentity>)> {
        let modules = self.wasm_modules.values().map(|asset| {
            (
                asset
                    .wasm
                    .as_deref()
                    .expect("validated Wasm provider asset"),
                asset,
            )
        });
        let helper = modules
            .clone()
            .find_map(|(asset, site)| asset.helper.as_deref().map(|helper| (helper, site)));
        helper
            .into_iter()
            .chain(modules)
            .map(|(asset, site)| (asset, Some(site)))
            .chain(self.core_wasm.values().map(|&asset| (asset, None)))
    }

    pub(crate) fn runtime_module_specifiers(&self) -> &BTreeSet<String> {
        &self.runtime_module_specifiers
    }
}

#[cfg(test)]
#[path = "tests/runtime_emission_plan_tests.rs"]
mod tests;
