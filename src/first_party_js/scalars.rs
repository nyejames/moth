//! Prepare compiler-owned modules once, before registration. The closed profile accepts
//! named imports from earlier files and a single function export per file. Linking drops
//! only the validated module preamble and keeps the original implementation bytes.

use crate::builder_surface::core_packages::scalar_files::{FILES, ScalarJsFile};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::projects::html_project::external_js::parser::parsed_js_module::ParsedRuntimeImport;
use crate::projects::html_project::external_js::parser::{JsExportKind, scan_exports};
use crate::projects::html_project::external_js::runtime_module_registry::RuntimeModuleRegistry;
use std::sync::LazyLock;

static SOURCES: LazyLock<Vec<&str>> = LazyLock::new(|| {
    let registry = RuntimeModuleRegistry::scalar_files();
    FILES
        .iter()
        .enumerate()
        .map(|(index, file)| {
            prepare(file, &FILES[..index], &registry).unwrap_or_else(|reason| {
                // The manifest and sources are sealed into this compiler, never supplied by a project.
                crate::compiler_bug!(
                    CompilerStage::DependencyResolution,
                    "invalid compiler-owned scalar module {}: {reason}",
                    file.module
                )
            })
        })
        .collect()
});

pub(crate) fn prepared_sources() -> &'static [&'static str] {
    &SOURCES
}

pub(super) fn prepare<'a>(
    file: &'a ScalarJsFile,
    earlier: &[&ScalarJsFile],
    registry: &RuntimeModuleRegistry,
) -> Result<&'a str, &'static str> {
    if earlier
        .iter()
        .any(|other| other.module == file.module || other.export == file.export)
    {
        return Err("duplicate module or helper identity");
    }
    let scan = scan_exports(file.source, registry);
    if !scan.diagnostics.is_empty() || scan.declarations.len() != 1 {
        return Err("unsupported module syntax or import");
    }
    let [export] = scan.exports.as_slice() else {
        return Err("expected one implementation export");
    };
    if export.js_name != file.export
        || export.kind
            != (JsExportKind::Callable {
                parameter_count: file.arity,
            })
    {
        return Err("implementation export does not match the adapter");
    }
    let cursor = check_imports(file, earlier, file.source, &scan.runtime_imports)?;
    if !file
        .source
        .get(cursor..export.span.byte_start)
        .is_some_and(|gap| gap.trim().is_empty())
    {
        return Err("expected only named imports before the export");
    }
    export.scalar_function(file.source, registry, &scan.runtime_imports)
}

/// Check the identical ordered dependency contract for on-disk audits and embedded linking.
/// The returned offset ends the preamble that the linker may erase.
pub(super) fn check_imports(
    file: &ScalarJsFile,
    earlier: &[&ScalarJsFile],
    source: &str,
    imports: &[ParsedRuntimeImport],
) -> Result<usize, &'static str> {
    if imports.len() != file.imports.len() {
        return Err("missing or undeclared helper import");
    }
    let mut cursor = 0;
    for (import, required) in imports.iter().zip(file.imports) {
        if !earlier
            .iter()
            .any(|previous| std::ptr::eq(*previous, *required))
            || import.module_name != required.module
            || import.imported_names != [required.export]
            || !source
                .get(cursor..import.span.byte_start)
                .is_some_and(|gap| gap.trim().is_empty())
        {
            return Err("unavailable, cyclic or incompatible helper dependency");
        }
        // The ordinary scanner's recovery span can include other tokens. Never erase
        // them while linking. Private files use one canonical named import spelling.
        let statement = &source[import.span.byte_start..import.span.byte_end];
        if statement
            .strip_prefix("import { ")
            .and_then(|tail| tail.strip_prefix(required.export))
            .and_then(|tail| tail.strip_prefix(" } from \""))
            .and_then(|tail| tail.strip_prefix(required.module))
            != Some("\";")
        {
            return Err("expected a complete named scalar import");
        }
        cursor = import.span.byte_end;
    }
    Ok(cursor)
}
