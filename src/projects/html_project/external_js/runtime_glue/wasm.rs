//! Emits readiness and scalar carrier adaptation for the HTML-hosted Wasm binding profile.

use super::exports::{ReferencedExport, ReferencedExportReturn};
use crate::backends::js::escape_js_string;
use crate::builder_surface::external_import_providers::provider::PreparedWasmAsset;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::external_packages::{ExternalAbiType, ExternalSignatureType};
use crate::projects::html_project::external_wat::SCALAR_HELPER;
use crate::projects::html_project::js_path::append_startup_fault_report;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt::Write as _;

/// One startup per asset URL in the glue module, including optional shared helper instances.
pub(super) struct ModuleStartup<'a> {
    module_indices: HashMap<&'a str, usize>,
    declarations: String,
    release_build: bool,
}

/// The scalar carrier shape already validated by the provider or trusted registration.
pub(super) struct ScalarWasmExport<'a> {
    pub(super) name: &'a str,
    pub(super) parameter_count: usize,
    pub(super) result: Option<FixedScalar>,
}

impl<'a> ModuleStartup<'a> {
    pub(super) fn new(release_build: bool) -> Self {
        Self {
            module_indices: HashMap::new(),
            declarations: String::new(),
            release_build,
        }
    }

    pub(super) fn require(
        &mut self,
        module_url: &'a str,
        helper_url: Option<&'a str>,
        asset: &PreparedWasmAsset,
    ) {
        if self.module_indices.contains_key(module_url) {
            return;
        }

        // A helper's exports must be available when the consumer is instantiated. Only prepared
        // metadata can request this import; user-authored names never enter JS identifier syntax.
        let helper = helper_url.map(|url| self.require_module(url, None));
        let module_index = self.require_module(module_url, helper);
        if !self.release_build {
            let path = escape_js_string(asset.logical_source_path.as_str());
            writeln!(
                self.declarations,
                "const __moth_wasm_source{module_index} = {path};"
            )
            .expect("writing Wasm source attribution into a String cannot fail");
        }
    }

    fn require_module(&mut self, url: &'a str, helper: Option<usize>) -> usize {
        let module_index = self.module_indices.len();
        match self.module_indices.entry(url) {
            Entry::Occupied(entry) => return *entry.get(),
            Entry::Vacant(entry) => entry.insert(module_index),
        };

        // Keep the export object out of Promise resolution: a valid export named "then" is callable.
        let url = escape_js_string(url);
        write!(
            self.declarations,
            "const __moth_wasm_exports{module_index} = (await __moth_load_wasm({url}"
        )
        .expect("writing Wasm startup into a String cannot fail");
        if let Some(helper_index) = helper {
            let module = escape_js_string(SCALAR_HELPER.module);
            let export = escape_js_string(SCALAR_HELPER.export);
            write!(
                self.declarations,
                ", {{ [{module}]: {{ [{export}]: __moth_wasm_exports{helper_index}[{export}] }} }}"
            )
            .expect("writing Wasm imports into a String cannot fail");
        }
        self.declarations.push_str(")).exports;\n");
        module_index
    }

    pub(super) fn write_to(&self, source: &mut String) {
        if self.declarations.is_empty() {
            return;
        }

        source.push_str(
            r#"
async function __moth_load_wasm(path, imports) {
    try {
        const url = new URL(path, import.meta.url);
        const response = await fetch(url);
        if (!response.ok) {
            throw new Error(`Failed to fetch external Wasm module ${url.href}: HTTP ${response.status}`);
        }
        const { instance } = await WebAssembly.instantiate(await response.arrayBuffer(), imports);
        return instance;
    } catch (error) {
"#,
        );
        // A rejected glue import prevents the page's own startup wrapper from running.
        append_startup_fault_report(source, "        ");
        source.push_str("        throw error;\n    }\n}\n");
        if !self.release_build {
            // The existing startup reporter reads this property. Attaching it must never replace
            // the trap, even if the host makes the thrown object non-extensible.
            source.push_str(
                r#"
function __moth_attribute_wasm_trap(error, file, line, column) {
    try {
        if (error instanceof WebAssembly.RuntimeError) {
            Object.defineProperty(error, "__moth_location", { value: { file, line, column } });
        }
    } catch (_) {}
}
"#,
            );
        }
        source.push_str(&self.declarations);
    }

    pub(super) fn write_external_wrapper(
        &self,
        source: &mut String,
        wrapper_name: &str,
        module_url: &str,
        asset: &PreparedWasmAsset,
        export: &ReferencedExport,
    ) -> Result<(), InfrastructureFailure> {
        use ExternalAbiType::Fixed;
        use ExternalSignatureType::Abi;
        use FixedScalar::{F32, F64, I32, I64, U32, U64};
        let result = match &export.return_contract {
            ReferencedExportReturn::Returns {
                return_types,
                is_fallible: false,
            } => match return_types.as_slice() {
                [] => None,
                [Abi(Fixed(scalar @ (I32 | I64 | U32 | U64 | F32 | F64)))] => Some(*scalar),
                _ => return Err(invalid_wasm_result(wrapper_name)),
            },
            _ => return Err(invalid_wasm_result(wrapper_name)),
        };
        self.write_wrapper(
            source,
            wrapper_name,
            module_url,
            asset,
            ScalarWasmExport {
                name: &export.export_name,
                parameter_count: export.parameter_types.len(),
                result,
            },
        );
        Ok(())
    }

    pub(super) fn write_wrapper(
        &self,
        source: &mut String,
        wrapper_name: &str,
        module_url: &str,
        asset: &PreparedWasmAsset,
        export: ScalarWasmExport<'_>,
    ) {
        // WebAssembly reads exact Moth Number/BigInt arguments as i32/i64 bit patterns. Only
        // unsigned results need reinterpretation because JS receives signed Wasm integers.
        // The HIR float boundary owns success validation and its fatal delivery.
        let (prefix, suffix) = match export.result {
            Some(FixedScalar::U32) => ("", " >>> 0"),
            Some(FixedScalar::U64) => ("BigInt.asUintN(64, ", ")"),
            _ => ("", ""),
        };

        let mut arguments = String::new();
        for index in 0..export.parameter_count {
            if index > 0 {
                arguments.push_str(", ");
            }
            write!(arguments, "arg{index}")
                .expect("writing Wasm arguments into a String cannot fail");
        }
        let module_index = self.module_indices[module_url];
        let trap_site = if self.release_build {
            None
        } else {
            asset.export_site(export.name)
        };
        let export_name = escape_js_string(export.name);

        writeln!(source, "export function {wrapper_name}({arguments}) {{")
            .expect("writing Wasm wrapper into a String cannot fail");
        let indent = if trap_site.is_some() {
            source.push_str("    try {\n");
            "        "
        } else {
            "    "
        };
        writeln!(
            source,
            "{indent}return {prefix}__moth_wasm_exports{module_index}[{export_name}]({arguments}){suffix};"
        )
        .expect("writing Wasm wrapper into a String cannot fail");
        if let Some(site) = trap_site {
            let (line, column) = (site.line, site.column);
            writeln!(
                source,
                "    }} catch (error) {{\n        __moth_attribute_wasm_trap(error, __moth_wasm_source{module_index}, {line}, {column});\n        throw error;\n    }}"
            )
            .expect("writing Wasm trap attribution into a String cannot fail");
        }
        source.push('}');
    }
}

fn invalid_wasm_result(wrapper_name: &str) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::ProjectBuildAssembly,
        format!("HTML JS glue received an unsupported scalar Wasm result for '{wrapper_name}'."),
    )
}
